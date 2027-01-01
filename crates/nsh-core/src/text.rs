use std::{
    any::Any,
    fmt,
    hash::{Hash, Hasher},
    ops::Range,
    sync::Arc,
};

use rustc_hash::FxHashMap;

use crate::{
    geometry::{Bounds, Point, Points, Size, point, px, size},
    ops::{EventMask, NodeId},
    style::{
        Color, DecorationStyle, EllipsizeMode, FontFamily, FontFeatureSettings, FontSmoothing,
        FontVariant, FontVariationSettings, TextAlign, TextDecoration, TextShadow, TextStyle,
        TextTransform, VerticalAlign,
    },
};

mod ui_scale;
pub mod woff;
pub(crate) use ui_scale::UiScaled;

/// Fully resolved character style of a text run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedTextStyle {
    /// Foreground color.
    pub color: Color,
    /// Font size.
    pub font_size: Points,
    /// Font weight, `100..=900`.
    pub font_weight: u16,
    /// Line height; zero means the font's natural line height.
    pub line_height: Points,
    /// Font family; `None` is the system font.
    pub font_family: Option<FontFamily>,
    /// Italic.
    pub italic: bool,
    /// Extra space between characters.
    pub letter_spacing: Points,
    /// A line height set as a multiple of the font size (0: none), kept
    /// so nested text with another size gets its own line height.
    pub line_height_multiple: f32,
    /// Underline / strikethrough.
    pub decoration: TextDecoration,
    /// Color of the decoration lines; `None` uses `color`.
    pub decoration_color: Option<Color>,
    /// How the decoration lines are drawn.
    pub decoration_style: DecorationStyle,
    /// Thickness of the decoration lines; `None` is the font's.
    pub decoration_thickness: Option<Points>,
    /// Distance of the underline below the baseline; `None` is the font's.
    pub underline_offset: Option<Points>,
    /// Case transform (applied by the core when building the text).
    pub transform: TextTransform,
    /// OpenType features (`fontVariant`).
    pub font_variant: FontVariant,
    /// Explicit OpenType features, overriding variant tags.
    pub font_feature_settings: FontFeatureSettings,
    /// The variable font axes set (`fontVariationSettings`), `wght` over `fontWeight`.
    pub font_variation_settings: FontVariationSettings,
    /// How glyph edges are smoothed. `None` leaves the rendering context's default in place.
    pub font_smoothing: Option<FontSmoothing>,
    /// The background of the nested text this run is in (drawing only).
    pub background: Option<TextBackground>,
    /// Hidden but laid out (`visibility: "hidden"` on the nested text this
    /// run is in, or on one around it): its characters keep their place in
    /// the lines, are not drawn (the core makes the run transparent, with
    /// no background) and are left out of copies and of what screen readers
    /// read ([`AttributedText::copied_text`], [`AttributedText::visible_text`]).
    pub hidden: bool,
    /// How far this run's baseline is raised above the line's, in points
    /// (negative: lowered): the `verticalAlign` (`sub`, `super`, a
    /// length) of the nested texts it is in, added up and resolved by the
    /// core ([`crate::VerticalAlign::baseline_shift`]). Layout: engines draw
    /// the run's glyphs, decorations and background that far up, and its
    /// line grows to hold them where they reach past the line's other
    /// content, as CSS grows a line box for a shifted inline box.
    pub baseline_shift: Points,
}

/// The background of a nested `<Text>` (`backgroundColor` and
/// `borderRadius` on a span): drawing only, behind its characters and
/// those of the spans inside it, on each line it reaches as the font's
/// ascent to descent around the baseline (as CSS paints inline boxes),
/// every line's box rounded alike (`box-decoration-break: clone`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextBackground {
    /// Fill color (never fully transparent).
    pub color: Color,
    /// Corner radius.
    pub radius: Points,
    /// The span that set it, so neighboring spans that look the same still
    /// get a box each.
    pub node: NodeId,
    /// Room above the font's ascent (the span's top padding): drawing only,
    /// as a CSS inline box's vertical padding, the line keeps its height.
    pub top: Points,
    /// Room below the font's descent (the span's bottom padding).
    pub bottom: Points,
}

/// A piece of a laid out line, in visual order, for
/// [`BackgroundBox::join`]: a cluster, glyph or run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LinePiece {
    /// Left edge.
    pub x: Points,
    /// Advance.
    pub width: Points,
    /// The background of its characters
    /// ([`AttributedText::background_at`]).
    pub background: Option<TextBackground>,
    /// Its font's ascent above the baseline (0 for an attachment).
    pub ascent: Points,
    /// Its font's descent below the baseline.
    pub descent: Points,
}

/// One box of a span's background on one line (see
/// [`BackgroundBox::join`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BackgroundBox {
    /// Left edge, in the coordinates of the pieces.
    pub x: Points,
    /// Width.
    pub width: Points,
    /// Top, above the baseline: the tallest ascent of its pieces.
    pub ascent: Points,
    /// Bottom, below the baseline.
    pub descent: Points,
    /// What fills it.
    pub background: TextBackground,
}

impl BackgroundBox {
    /// Calls `f` with the boxes of span backgrounds on one line, given its
    /// `pieces` in visual order: neighboring pieces of one background join
    /// into one box, cut to `(left, right)` (whitespace hanging past the
    /// line's end is not painted).
    pub fn join(
        pieces: impl IntoIterator<Item = LinePiece>,
        (left, right): (Points, Points),
        mut f: impl FnMut(BackgroundBox),
    ) {
        let mut current: Option<BackgroundBox> = None;
        let mut emit = |b: Option<BackgroundBox>| {
            if let Some(mut b) = b {
                b.ascent += b.background.top;
                b.descent += b.background.bottom;
                let x1 = (b.x + b.width).min(right);
                b.x = b.x.max(left);
                b.width = x1 - b.x;
                if b.width > Points::ZERO && b.ascent + b.descent > Points::ZERO {
                    f(b);
                }
            }
        };
        for p in pieces {
            let Some(background) = p.background else {
                emit(current.take());
                continue;
            };
            match &mut current {
                Some(b) if b.background == background => {
                    b.width = (p.x + p.width).max(b.x + b.width) - b.x;
                    b.ascent = b.ascent.max(p.ascent);
                    b.descent = b.descent.max(p.descent);
                }
                _ => {
                    emit(current.take());
                    current = Some(BackgroundBox {
                        x: p.x,
                        width: p.width,
                        ascent: p.ascent,
                        descent: p.descent,
                        background,
                    });
                }
            }
        }
        emit(current);
    }

    /// The radius of its corners: the background's, at most half its
    /// width or height.
    pub fn radius(&self) -> Points {
        self.background
            .radius
            .min(self.width / 2.0)
            .min((self.ascent + self.descent) / 2.0)
            .max(Points::ZERO)
    }
}

impl Default for ResolvedTextStyle {
    /// React Native defaults.
    fn default() -> Self {
        Self {
            color: Color::BLACK,
            font_size: px(14.0),
            font_weight: 400,
            line_height: Points::ZERO,
            font_family: None,
            italic: false,
            letter_spacing: Points::ZERO,
            decoration: TextDecoration {
                underline: false,
                line_through: false,
            },
            decoration_color: None,
            decoration_style: DecorationStyle::Solid,
            decoration_thickness: None,
            underline_offset: None,
            line_height_multiple: 0.0,
            transform: TextTransform::None,
            font_variant: FontVariant(0),
            font_feature_settings: FontFeatureSettings::default(),
            font_variation_settings: FontVariationSettings::default(),
            font_smoothing: None,
            background: None,
            hidden: false,
            baseline_shift: Points::ZERO,
        }
    }
}

impl ResolvedTextStyle {
    /// Applies the properties set on a node on top of the inherited style.
    #[inline]
    pub(crate) fn inherit(self, style: &TextStyle) -> Self {
        // Ems / percentages are of the inherited font size, like CSS.
        let font_size = match style.font_size_em {
            Some(em) => px(em * self.font_size.0),
            None => style.font_size.unwrap_or(self.font_size),
        };
        // A multiple follows each nested font size (unitless CSS
        // line-height); points stay points.
        let (line_height, line_height_multiple) = match (
            style.line_height_multiple,
            style.line_height,
            style.line_height_em,
        ) {
            (_, _, Some(em)) => (em * font_size, 0.0),
            (Some(m), _, _) => (m * font_size, m),
            (None, Some(points), _) => (points, 0.0),
            (None, None, _) if self.line_height_multiple > 0.0 => (
                self.line_height_multiple * font_size,
                self.line_height_multiple,
            ),
            (None, None, _) => (self.line_height, 0.0),
        };
        Self {
            color: style.color.unwrap_or(self.color),
            font_size,
            font_weight: style.font_weight.unwrap_or(self.font_weight),
            line_height,
            line_height_multiple,
            font_family: style.font_family.or(self.font_family),
            italic: style.italic.unwrap_or(self.italic),
            // Ems are of the node's own font size, then inherited as points.
            letter_spacing: match style.letter_spacing_em {
                Some(em) => em * font_size,
                None => style.letter_spacing.unwrap_or(self.letter_spacing),
            },
            decoration: style.decoration.unwrap_or(self.decoration),
            decoration_color: style.decoration_color.or(self.decoration_color),
            decoration_style: style.decoration_style.unwrap_or(self.decoration_style),
            decoration_thickness: style.decoration_thickness.or(self.decoration_thickness),
            underline_offset: style.underline_offset.or(self.underline_offset),
            transform: style.transform.unwrap_or(self.transform),
            font_variant: style.font_variant.unwrap_or(self.font_variant),
            font_feature_settings: style
                .font_feature_settings
                .unwrap_or(self.font_feature_settings),
            font_variation_settings: style
                .font_variation_settings
                .unwrap_or(self.font_variation_settings),
            font_smoothing: style.font_smoothing.or(self.font_smoothing),
            background: self.background,
            hidden: self.hidden,
            // Set by the core per span from its `verticalAlign`.
            baseline_shift: self.baseline_shift,
        }
    }

    /// The style hidden ([`Self::hidden`]): nothing of it is drawn, glyphs,
    /// decoration lines and background alike, and its metrics stay.
    #[must_use]
    pub(crate) fn hide(self) -> Self {
        Self {
            color: Color::TRANSPARENT,
            decoration_color: None,
            background: None,
            hidden: true,
            ..self
        }
    }

    /// The line height [`ApproxTextEngine`] and offscreen estimates give
    /// this style: its explicit `line_height`, `line_height_multiple` of
    /// `font_size` (clamped to at least 1 pt), or `1.2 × font_size`.
    #[doc(hidden)]
    #[inline]
    pub fn approx_line_height(&self) -> Points {
        let font = self.font_size.max(px(1.0));
        if self.line_height > Points::ZERO {
            self.line_height
        } else if self.line_height_multiple > 0.0 {
            font * self.line_height_multiple
        } else {
            font * 1.2
        }
    }

    /// True if both styles produce the same glyph metrics (colors and
    /// decorations ignored).
    #[inline]
    fn layout_eq(&self, other: &Self) -> bool {
        self.font_size == other.font_size
            && self.font_weight == other.font_weight
            && self.line_height == other.line_height
            && self.font_family == other.font_family
            && self.italic == other.italic
            && self.letter_spacing == other.letter_spacing
            && self.font_variant == other.font_variant
            && self.font_feature_settings == other.font_feature_settings
            && self.font_variation_settings == other.font_variation_settings
            && self.baseline_shift == other.baseline_shift
    }
}

/// Whether two span lists over one string style every character alike
/// but for the colors and what is hidden ([`AttributedText::same_but_colors`]).
fn spans_same_but_colors(a: &[TextSpan], b: &[TextSpan]) -> bool {
    let colorless = |s: &ResolvedTextStyle| ResolvedTextStyle {
        color: Color::TRANSPARENT,
        decoration_color: None,
        background: s.background.map(|b| TextBackground {
            color: Color::TRANSPARENT,
            ..b
        }),
        // Hidden characters keep their place in the lines: whether a run is
        // drawn is decided when drawing, as its colors are.
        hidden: false,
        ..*s
    };
    // Both cover the string end to end: walk the pieces where they overlap.
    let (mut a, mut b) = (a.iter().peekable(), b.iter().peekable());
    loop {
        match (a.peek(), b.peek()) {
            (None, None) => return true,
            (Some(x), Some(y)) => {
                let overlap = x.start < y.end && y.start < x.end;
                if !overlap || colorless(&x.style) != colorless(&y.style) {
                    return false;
                }
                match x.end.cmp(&y.end) {
                    std::cmp::Ordering::Less => {
                        a.next();
                    }
                    std::cmp::Ordering::Greater => {
                        b.next();
                    }
                    std::cmp::Ordering::Equal => {
                        a.next();
                        b.next();
                    }
                }
            }
            _ => return false,
        }
    }
}

/// A run of characters with one style.
///
/// Offsets are in UTF-16 code units, which is what both Apple
/// (`NSAttributedString`) and Android (`Spannable`) text APIs index by.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextSpan {
    /// Start offset (UTF-16 units, inclusive).
    pub start: u32,
    /// End offset (UTF-16 units, exclusive).
    pub end: u32,
    /// Style of the run.
    pub style: ResolvedTextStyle,
}

/// The merged content of a `<text>` block: its own text plus all nested
/// spans and raw text nodes, flattened into one string with style runs.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AttributedText {
    /// The full string.
    pub text: String,
    /// Non-overlapping, sorted style runs covering `text`.
    pub spans: Vec<TextSpan>,
    /// The root paragraph's strut when the core mounted the text (`None`
    /// for a directly constructed text, whose engines keep their historic
    /// first-span fallback). A nested span's smaller resolved line height
    /// never lowers the paragraph below this strut, while a taller inline
    /// box can still grow its own line.
    #[doc(hidden)]
    pub paragraph_strut: Option<ResolvedTextStyle>,
    /// Paragraph alignment.
    pub align: TextAlign,
    /// Maximum number of lines; 0 means no limit (`numberOfLines`).
    pub max_lines: u32,
    /// How text beyond `max_lines` is cut.
    pub ellipsize: EllipsizeMode,
    /// Lines never wrap (`whitespace-nowrap`): measured at their natural
    /// width, overflowing the box.
    pub no_wrap: bool,
    /// Shadow behind the whole block (drawing only, not layout).
    pub shadow: Option<TextShadow>,
    /// Nested `<text>` spans that take presses (they may nest).
    pub links: Vec<TextLink>,
    /// Where links of [`links`](Self::links) go: the `href` of their span
    /// (`nsh-base`'s `TextView` gives its links their URL), by the link's
    /// index there. It changes nothing drawn or laid out; a platform that
    /// makes links hyperlinks takes it (the web draws a link's characters
    /// as an `<a href>`). Hidden: only the web reads it so far, so it is
    /// not yet a stable part of the core's API.
    #[doc(hidden)]
    pub link_hrefs: Vec<LinkHref>,
    /// Nested `<Text>` spans with a `testID` (they may nest). Platforms
    /// draw nothing from them. Tests name a span by its id.
    pub test_ids: Vec<SpanTestId>,
    /// What attachments give in place of their placeholder when the text
    /// is copied (`copyText` of a view inside the text), in text order.
    /// Platforms draw nothing from them: they are what
    /// [`AttributedText::copied_text`] puts where the attachment is.
    pub copy_texts: Vec<AttachmentCopyText>,
    /// `writingDirection`: right to left (`Some(true)`), left to right, or
    /// from the content (`None`).
    pub writing_direction: Option<bool>,
    /// The block is laid out right to left: `auto` alignment is the right
    /// side.
    pub rtl: bool,
    /// Active BCP 47 locale for platform glyph selection (such as CJK Han unification variants).
    pub locale: Option<crate::platform::Locale>,
    /// A long press copies the text (`userSelect: "text"` or `select-text`;
    /// drawing only): `Some(false)` when set off, `None` when not set, which
    /// is not selectable except where text is by default (desktop
    /// browsers). [`is_selectable`](Self::is_selectable) is whether it is asked for.
    pub selectable: Option<bool>,
    /// The highlight of the selection of selectable text (`selectionColor`);
    /// the platform's tint when `None`.
    pub selection_color: Option<Color>,
    /// Inline views and images, in text order: each is an object
    /// replacement character (U+FFFC) the engine gives the attachment's
    /// size. Their optional alignment is passed separately to
    /// `TextEngine::prepare_aligned`; `prepare` places them on the baseline.
    pub attachments: Vec<TextAttachment>,
}

/// A view or image inside a text block (see
/// [`AttributedText::attachments`]).
///
/// Optional placement is held by [`AttachmentAlignments`], leaving this
/// struct's three-field construction compatible with existing engines.
/// Every engine places it with the same rule: its top
/// [`ascent`](Self::ascent) above the baseline, the line reserving its
/// [`extent`](Self::extent) (so a line grows where the attachment reaches
/// past the font around it). Only the font's metrics are the platform's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextAttachment {
    /// Its placeholder character (UTF-16 offset).
    pub index: u32,
    /// Width.
    pub width: Points,
    /// Height.
    pub height: Points,
}

/// The vertical metrics of the font around an attachment (the style of
/// its placeholder), which [`TextAttachment::ascent`] places it against.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub struct FontExtent {
    /// Above the baseline (positive).
    pub ascent: Points,
    /// Below the baseline (positive).
    pub descent: Points,
    /// Height of lowercase letters.
    pub x_height: Points,
}

impl FontExtent {
    /// A font's ascent, descent and x height.
    pub fn new(ascent: Points, descent: Points, x_height: Points) -> Self {
        Self {
            ascent,
            descent,
            x_height,
        }
    }
}

impl TextAttachment {
    /// The distance of its top above the baseline (negative: below it),
    /// in a line of `font`: CSS `vertical-align` for a replaced inline
    /// box. `baseline` needs no metrics (the height, whatever `font` is).
    ///
    /// The values that shift the baseline (`sub`, `super`, a length) need
    /// the font size and line height around the attachment, which the core
    /// resolves: it stores such an attachment as on the baseline with its
    /// shift ([`AttachmentAlignments::shift`]), which
    /// [`AttachmentAlignments::ascent`] adds. Here they stand on the
    /// baseline.
    pub fn ascent(&self, font: FontExtent, align: VerticalAlign) -> Points {
        let h = self.height;
        match align {
            VerticalAlign::Baseline
            | VerticalAlign::Sub
            | VerticalAlign::Super
            | VerticalAlign::Length(_)
            | VerticalAlign::Percent(_) => h,
            VerticalAlign::TextTop => font.ascent,
            VerticalAlign::TextBottom => h - font.descent,
            VerticalAlign::Middle => (h + font.x_height) / 2.0,
        }
    }

    /// What its line reserves for it above and below the baseline (each
    /// at least 0): with the font's own, the line's extent, so the line
    /// grows where the attachment reaches past the font. Engines give the
    /// placeholder these metrics (a run delegate's ascent and descent, a
    /// replacement span's font metrics) and draw its top
    /// [`ascent`](Self::ascent) above the baseline.
    pub fn extent(&self, font: FontExtent, align: VerticalAlign) -> (Points, Points) {
        let ascent = self.ascent(font, align);
        (
            ascent.max(Points::ZERO),
            (self.height - ascent).max(Points::ZERO),
        )
    }
}

/// Optional alignment of inline attachments, keyed by their UTF-16 offsets.
/// Kept separately so existing `TextAttachment` and `AttributedText` literals
/// and custom text engines remain source compatible.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub struct AttachmentAlignments {
    values: Vec<(u32, VerticalAlign)>,
    /// How far below its top an attachment's own baseline is, where it
    /// has one (the first baseline of the text in it): the bits of the points, so the table
    /// compares and hashes.
    baselines: Vec<(u32, u32)>,
    /// How far an attachment's baseline is raised above the line's
    /// (`verticalAlign: super`, a length): the bits of the points.
    shifts: Vec<(u32, u32)>,
}

impl AttachmentAlignments {
    /// The alignment at `index`; unspecified attachments stand on the baseline.
    pub fn get(&self, index: u32) -> VerticalAlign {
        self.values
            .binary_search_by_key(&index, |v| v.0)
            .map_or(VerticalAlign::Baseline, |i| self.values[i].1)
    }

    /// Sets an attachment's alignment. Baseline needs no stored entry.
    pub fn set(&mut self, index: u32, align: VerticalAlign) {
        match self.values.binary_search_by_key(&index, |v| v.0) {
            Ok(i) if align == VerticalAlign::Baseline => {
                self.values.remove(i);
            }
            Ok(i) => self.values[i].1 = align,
            Err(i) if align != VerticalAlign::Baseline => self.values.insert(i, (index, align)),
            Err(_) => {}
        }
    }

    /// How far below its top the attachment at `index` has its own
    /// baseline (the first line of the text inside it), if it has one:
    /// [`VerticalAlign::Baseline`] puts that on the line's baseline, as
    /// CSS aligns an `inline-flex` box, where an attachment without one
    /// stands on its bottom edge.
    pub fn baseline(&self, index: u32) -> Option<Points> {
        self.baselines
            .binary_search_by_key(&index, |v| v.0)
            .ok()
            .map(|i| Points(f32::from_bits(self.baselines[i].1)))
    }

    /// The attachments' own baselines, in text order.
    pub(crate) fn baselines(&self) -> impl Iterator<Item = Points> {
        self.baselines.iter().map(|b| Points(f32::from_bits(b.1)))
    }

    /// Sets or clears the attachment's own baseline
    /// ([`Self::baseline`]).
    pub fn set_baseline(&mut self, index: u32, baseline: Option<Points>) {
        match (
            self.baselines.binary_search_by_key(&index, |v| v.0),
            baseline,
        ) {
            (Ok(i), Some(b)) => self.baselines[i].1 = b.0.to_bits(),
            (Ok(i), None) => {
                self.baselines.remove(i);
            }
            (Err(i), Some(b)) => self.baselines.insert(i, (index, b.0.to_bits())),
            (Err(_), None) => {}
        }
    }

    /// How far the baseline the attachment at `index` stands on is raised
    /// above the line's (negative: lowered): its `verticalAlign`'s `sub`,
    /// `super` or length, resolved by the core
    /// ([`VerticalAlign::baseline_shift`]). Zero when it has none.
    #[doc(hidden)]
    pub fn shift(&self, index: u32) -> Points {
        self.shifts
            .binary_search_by_key(&index, |v| v.0)
            .map_or(Points::ZERO, |i| Points(f32::from_bits(self.shifts[i].1)))
    }

    /// Sets the attachment's baseline shift ([`Self::shift`]); zero clears
    /// it.
    pub(crate) fn set_shift(&mut self, index: u32, shift: Points) {
        let shift = (shift != Points::ZERO && shift.0.is_finite()).then_some(shift);
        match (self.shifts.binary_search_by_key(&index, |v| v.0), shift) {
            (Ok(i), Some(s)) => self.shifts[i].1 = s.0.to_bits(),
            (Ok(i), None) => {
                self.shifts.remove(i);
            }
            (Err(i), Some(s)) => self.shifts.insert(i, (index, s.0.to_bits())),
            (Err(_), None) => {}
        }
    }

    /// The distance of attachment `a`'s top above the baseline in a line
    /// of `font` ([`TextAttachment::ascent`]), by its alignment here: on
    /// the baseline, an attachment with a baseline of its own
    /// ([`Self::baseline`]) puts that one there, and a shifted one
    /// ([`Self::shift`]) stands that much higher. What every engine places
    /// an attachment by.
    pub fn ascent(&self, a: &TextAttachment, font: FontExtent) -> Points {
        let ascent = match (self.get(a.index), self.baseline(a.index)) {
            (VerticalAlign::Baseline, Some(baseline)) => baseline.max(Points::ZERO).min(a.height),
            (align, _) => a.ascent(font, align),
        };
        ascent + self.shift(a.index)
    }

    /// What attachment `a`'s line reserves for it above and below the
    /// baseline ([`TextAttachment::extent`]), by its alignment here.
    pub fn extent(&self, a: &TextAttachment, font: FontExtent) -> (Points, Points) {
        let ascent = self.ascent(a, font);
        (
            ascent.max(Points::ZERO),
            (a.height - ascent).max(Points::ZERO),
        )
    }

    /// Appends an attachment and records its alignment.
    pub fn push(
        &mut self,
        text: &mut AttributedText,
        size: Size<Points>,
        align: VerticalAlign,
        style: ResolvedTextStyle,
    ) {
        self.set(text.len_utf16(), align);
        text.push_attachment(size, style);
    }

    /// Whether all attachments use the default baseline alignment.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty() && self.baselines.is_empty() && self.shifts.is_empty()
    }

    /// Whether the two texts have the same layout hash when `merge_paint_spans`
    /// controls whether adjacent paint-only spans coalesce.
    pub(crate) fn layout_hash_for(&self, text: &AttributedText, merge_paint_spans: bool) -> u64 {
        if self.is_empty() {
            return text.layout_hash_for(merge_paint_spans);
        }
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        text.layout_hash_for(merge_paint_spans).hash(&mut h);
        self.hash(&mut h);
        h.finish()
    }

    /// The text's layout hash including attachment alignment.
    pub fn layout_hash(&self, text: &AttributedText) -> u64 {
        self.layout_hash_for(text, false)
    }
}

/// Whether the grapheme cluster `c` is drawn as a color emoji: a character
/// of emoji presentation or one asked for with U+FE0F, unless U+FE0E asks
/// for text.
fn is_emoji_presentation(c: &str) -> bool {
    use unicode_properties::{EmojiStatus, UnicodeEmoji};
    !c.contains('\u{FE0E}')
        && c.chars().any(|ch| {
            ch == '\u{FE0F}'
                || matches!(
                    ch.emoji_status(),
                    EmojiStatus::EmojiPresentation
                        | EmojiStatus::EmojiPresentationAndModifierBase
                        | EmojiStatus::EmojiPresentationAndEmojiComponent
                        | EmojiStatus::EmojiPresentationAndModifierAndEmojiComponent
                )
        })
}

/// The length of `s` in UTF-16 units.
fn utf16_len(s: &str) -> u32 {
    if s.is_ascii() {
        return s.len() as u32;
    }
    s.chars().map(|c| c.len_utf16() as u32).sum()
}

/// Appends `s` to `out` with the characters HTML gives a meaning (`&`, `<`,
/// `>`, `"`) escaped: text or an attribute's value of a copy's `text/html`.
pub(crate) fn escape_html(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}

/// The byte offset in `s` of the UTF-16 offset `to` and the UTF-16 offset
/// it is at, counting on from byte `byte`, which is at UTF-16 offset `at`:
/// the end of `s` past it, the start of a character whose surrogate pair
/// `to` splits.
fn seek(s: &str, mut byte: usize, mut at: u32, to: u32) -> (usize, u32) {
    for c in s[byte..].chars() {
        let next = at + c.len_utf16() as u32;
        if next > to {
            break;
        }
        (at, byte) = (next, byte + c.len_utf8());
    }
    (byte, at)
}

/// The character standing for an attachment.
pub const ATTACHMENT_CHAR: char = '\u{FFFC}';

/// The character the core glues a span's horizontal padding to its text
/// with (UAX #14 WJ, U+2060 WORD JOINER): after the empty attachment
/// ([`TextAttachment::height`] 0) that pads its start, before the one
/// that pads its end. An attachment whose outer edge would split a word
/// stands on it too, in place of [`ATTACHMENT_CHAR`]
/// (`AttributedText::join_padding`). Every engine's line breaker keeps the
/// characters on both sides of it together, so a line never breaks between
/// a padded span's text and its padding, and breaks before the padding at
/// its start and after the padding at its end as it would around the span's
/// characters. It is the default ignorable U+2060, which no engine draws
/// or gives an advance; copies, screen readers and [`TextGeometry`] leave
/// it out as they do the padding.
pub(crate) const PADDING_GLUE: char = '\u{2060}';

/// A nested `<text>` span with press listeners: presses on its characters
/// go to it rather than to the block. It is a stop of the keyboard focus
/// of its own ([`Self::focus_stop`]): Tab reaches it after its text view,
/// in text order, the platform reports `FOCUSED` (`focus:`) and `Focus` /
/// `Blur` for the span's node and presses it on Return, as a view that
/// takes presses. A span with a hint watching it and no press listeners (a
/// `RichEditor`'s link mark) is one too, for the pointer only: its events
/// are `MouseEnter` / `MouseLeave`, it is no stop of Tab, and presses on
/// its characters go to the views around, as the platforms route only
/// links whose events take presses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextLink {
    /// Start offset (UTF-16 units, inclusive).
    pub start: u32,
    /// End offset (UTF-16 units, exclusive).
    pub end: u32,
    /// The span's node.
    pub node: NodeId,
    /// Its listeners.
    pub events: EventMask,
    /// A stop of Tab (`ViewProps::focus_stop` of the span: unless
    /// `focusable={false}` or disabled).
    pub focus_stop: bool,
}

/// A nested `<Text>` span with a `testID` ([`AttributedText::test_ids`]).
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct SpanTestId {
    /// Start offset (UTF-16 units, inclusive).
    pub start: u32,
    /// End offset (UTF-16 units, exclusive).
    pub end: u32,
    /// Its `testID`.
    pub test_id: Arc<str>,
}

/// Where a link of a text goes (`AttributedText::link_hrefs`). Hidden, as
/// that field is.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct LinkHref {
    /// The link's index in [`AttributedText::links`].
    pub link: u32,
    /// Its span's `href`: a URL or a path of the app's, as a `Link`'s.
    pub href: Arc<str>,
}

impl LinkHref {
    /// Link `link` of the text goes to `href`.
    pub fn new(link: u32, href: impl Into<Arc<str>>) -> Self {
        Self {
            link,
            href: href.into(),
        }
    }
}

/// What an attachment of a text gives when the text is copied
/// ([`AttributedText::copy_texts`]): a formula's source, an emoji image's
/// character.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct AttachmentCopyText {
    /// The attachment's placeholder character (UTF-16 offset,
    /// [`TextAttachment::index`]).
    pub index: u32,
    /// What a copy gives in its place.
    pub text: Arc<str>,
}

impl AttachmentCopyText {
    /// `text` in place of the attachment at UTF-16 offset `index`.
    pub fn new(index: u32, text: impl Into<Arc<str>>) -> Self {
        Self {
            index,
            text: text.into(),
        }
    }
}

const PADDING_PAIR: usize = ATTACHMENT_CHAR.len_utf8() + PADDING_GLUE.len_utf8();

/// For each UAX #14 class, the classes that never start a line right after it
/// (a bit each, both by `BreakClass as u8`), so padding between the two adds a
/// break. A few classes need the characters before them too, see
/// [`padding_break`]. `padding_break_tables_match_the_algorithm` prints it anew.
#[rustfmt::skip]
const HOLDS: [u64; 43] = [
    0x000_0000_0000, 0x000_0000_0004, 0x000_0000_0000, 0x608_7fff_57df, 0x000_0000_0000,
    0x000_0000_0000, 0x7ff_ffff_ffdf, 0x000_0000_0297, 0x7ff_ffff_ffdf, 0x000_0887_02d7,
    0x7ff_ffff_ffdf, 0x000_48df_5fdf, 0x000_48df_56df, 0x7ff_ffff_7fdf, 0x000_49df_56df,
    0x000_08c7_07df, 0x000_4edf_57df, 0x608_7fdf_57df, 0x000_48df_57df, 0x000_48df_57df,
    0x000_48df_57df, 0x7ff_ffff_ffdf, 0x7ff_ffff_ffdf, 0x608_79df_57df, 0x608_7fff_57df,
    0x608_79ff_57df, 0x6ff_f9ff_57df, 0x008_49df_57df, 0x608_7fff_57df, 0x608_7fff_57df,
    0x000_48df_57df, 0x001_4adf_57df, 0x000_4adf_57df, 0x0c0_4adf_57df, 0x080_4adf_57df,
    0x608_7fff_57df, 0x000_4adf_57df, 0x066_4adf_57df, 0x0c0_4adf_57df, 0x080_4adf_57df,
    0x100_48df_57df, 0x608_7fff_57df, 0x608_7fff_57df,
];

/// The classes that hold an attachment right after them (LB11 to LB19).
const HOLDS_PADDING_AFTER: u64 = 0x000_0060_0540;

/// The classes an attachment right before them holds.
const HOLDS_PADDING_BEFORE: u64 = 0x000_08c7_07df;

/// What [`padding_break`] keeps from one edge of a paragraph to the next.
#[derive(Default)]
struct PaddingEdges {
    /// The spacers right beside each other around the last one.
    run: std::ops::Range<usize>,
    /// Room for the text without them.
    plain: String,
    /// The paragraph's direction, `None` from each line's content.
    right_to_left: Option<bool>,
    /// Whether the whole paragraph runs left to right, once looked up.
    one_way: Option<bool>,
    /// Nothing but plain neutrals up to here since the last letter.
    left_to: usize,
    /// Where the line starts that holds byte `seen`.
    line: usize,
    seen: usize,
}

/// Whether padding from `start` to `end` looks the same on U+2060 as on
/// U+FFFC. U+2060 is transparent to cursive joining, so letters would join
/// across the padding. It also takes the bidi level of what precedes it, where
/// U+FFFC takes that of the letters around it: beside a digit or punctuation
/// the padding could stand on the wrong side of a word. The levels are the same
/// between two letters that run left to right, whatever stands between those
/// and the padding.
fn joiner_hides(
    s: &str,
    pads: &[(usize, u32)],
    (start, a): (usize, char),
    (end, b): (usize, char),
    edges: &mut PaddingEdges,
) -> bool {
    let cursive = |c| matches!(c, '\u{1800}'..='\u{18AF}' | '\u{A840}'..='\u{A877}');
    if cursive(a) && cursive(b) {
        return false;
    }
    let one_way = || edges.right_to_left != Some(true) && runs_one_way(s, pads.len());
    *edges.one_way.get_or_insert_with(one_way) || stays_level(s, (start, a), (end, b), edges)
}

/// [`joiner_hides`] for a text that may run both ways, by the letters nearest
/// to the padding.
#[inline(never)]
fn stays_level(
    s: &str,
    (start, a): (usize, char),
    (end, b): (usize, char),
    edges: &mut PaddingEdges,
) -> bool {
    let hebrew =
        |c| matches!(c, '\u{5D0}'..='\u{5F2}' | '\u{FB1F}'..='\u{FB28}' | '\u{FB2A}'..='\u{FB4F}');
    // Or still between the two letters of the edge before this one.
    if end < edges.left_to || hebrew(a) && hebrew(b) {
        return true;
    }
    let (before, after) = (&s[..start], &s[end..]);
    // A row of digits, spaces and marks as long as `first_strong` looks.
    if let Some(row) = before.as_bytes().last_chunk::<REACH>()
        && row.iter().fold(true, |all, c| all & (c & 0xE0 == 0x20))
    {
        return false;
    }
    let before = if a.is_ascii_alphabetic() {
        Strong::Left
    } else {
        first_strong(&mut before.chars().rev())
    };
    if before == Strong::Other {
        return false;
    }
    let mut rest = after.chars();
    match first_strong(&mut rest) {
        Strong::Other => false,
        Strong::Left if before == Strong::Left => {
            edges.left_to = s.len() - rest.as_str().len();
            true
        }
        _ => edges.right_to_left.map_or_else(
            || {
                if let Some(at) = s[edges.seen..start].rfind('\n') {
                    edges.line = edges.seen + at + 1;
                }
                edges.seen = start;
                first_strong(&mut s[edges.line..].chars()) != Strong::Other
            },
            |right| !right,
        ),
    }
}

/// Whether nothing in `s` runs right to left or changes the direction, so
/// every character of a left-to-right paragraph has the same level. Goes by
/// the UTF-8 bytes, 16 at a time on most processors: some characters that do
/// neither count too, and [`first_strong`] looks at those. So it does at a
/// text that is long for its `pads`, where that reads less.
fn runs_one_way(s: &str, pads: usize) -> bool {
    // Sixteen characters' first bytes, each with the two bytes after it.
    let turns = |w: &[u8; 18]| {
        let mut found = false;
        for i in 0..16 {
            let (a, b, c) = (w[i], w[i + 1], w[i + 2]);
            // U+0580 to U+07FF, and U+0800 to U+08FF.
            found |= (a.wrapping_sub(0xD6) < 10)
                | ((a == 0xE0) & (b < 0xA4))
                // U+2000 to U+200F, U+2028 to U+203F and U+2061 to U+207F.
                | ((a == 0xE2) & (b == 0x80) & (c.wrapping_sub(0x90) >= 0x18))
                | ((a == 0xE2) & (b == 0x81) & (c > 0xA0))
                // U+FB00 to U+FEFF, and past U+FFFF all but U+1F000 to U+1FFFF.
                | ((a == 0xEF) & (b.wrapping_sub(0xAC) < 0x10))
                | ((a >= 0xF0) & (b != 0x9F));
        }
        found
    };
    if s.len() > pads * 64 {
        return false;
    }
    let mut rest = s.as_bytes();
    while let Some(w) = rest.first_chunk() {
        if turns(w) {
            return false;
        }
        rest = &rest[16..];
    }
    let mut end = [0; 18];
    end[..rest.len()].copy_from_slice(rest);
    !turns(&end)
}

/// How many characters [`first_strong`] looks at.
const REACH: usize = 32;

/// The first character that gives its neighbors a direction.
#[derive(Clone, Copy, PartialEq)]
enum Strong {
    /// It runs left to right, with nothing but plain neutrals before it.
    Left,
    /// It may run right to left, or is a bidi control, or is too far away.
    Other,
    /// The paragraph's direction decides: it has no such character there, or
    /// one that runs left to right past what may be a bracket, which takes
    /// the paragraph's direction (UAX #9 N0).
    Paragraph,
}

/// Padding characters in between count for nothing.
fn first_strong(chars: &mut impl Iterator<Item = char>) -> Strong {
    const NEUTRAL: u8 = 0;
    const LETTER: u8 = 1;
    const BRACKET: u8 = 2;
    const LINE: u8 = 3;
    const OTHER: u8 = 4;
    const ASCII: [u8; 128] = {
        let mut kinds = [NEUTRAL; 128];
        let mut c = 0;
        while c < 128 {
            kinds[c] = match c as u8 {
                b'a'..=b'z' | b'A'..=b'Z' => LETTER,
                b'(' | b')' | b'[' | b']' | b'{' | b'}' => BRACKET,
                b'\n' => LINE,
                b'\r' | 0x1C..=0x1F => OTHER,
                _ => NEUTRAL,
            };
            c += 1;
        }
        kinds
    };
    let mut left = Strong::Left;
    let mut room = REACH;
    for c in chars {
        let kind = if c.is_ascii() {
            ASCII[c as usize]
        } else if matches!(c, PADDING_GLUE | ATTACHMENT_CHAR) {
            continue;
        } else if matches!(c, '\u{2190}'..='\u{2307}') {
            NEUTRAL
        } else if matches!(c, '\u{30A1}'..='\u{30FA}' | '\u{30FC}'..='\u{30FF}' | '\u{4E00}'..='\u{9FFF}')
        {
            LETTER
        } else {
            match c {
                '\u{85}' => OTHER,
                '\u{80}'..='\u{BF}' | '\u{D7}' | '\u{F7}' => NEUTRAL,
                // Latin, Greek, Cyrillic, Thai, hiragana, rarer Han and Hangul.
                // Others that run left to right count as neutral: that only
                // looks further.
                '\u{C0}'..='\u{2B8}'
                | '\u{388}'..='\u{3F5}'
                | '\u{400}'..='\u{481}'
                | '\u{48A}'..='\u{52F}'
                | '\u{E01}'..='\u{E30}'
                | '\u{3041}'..='\u{3096}'
                | '\u{3400}'..='\u{4DBF}'
                | '\u{AC00}'..='\u{D7A3}' => LETTER,
                '\u{200E}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => {
                    OTHER
                }
                c if crate::core::is_right_to_left(c) => OTHER,
                // Blocks with brackets: Tibetan, Ogham, punctuation,
                // mathematics, CJK and full-width forms.
                '\u{F3A}'..='\u{F3D}'
                | '\u{169B}'..='\u{169C}'
                | '\u{2045}'..='\u{2046}'
                | '\u{207D}'..='\u{208E}'
                | '\u{2308}'..='\u{232A}'
                | '\u{2768}'..='\u{2775}'
                | '\u{27C5}'..='\u{27EF}'
                | '\u{2983}'..='\u{29FD}'
                | '\u{2E22}'..='\u{2E5C}'
                | '\u{3008}'..='\u{301B}'
                | '\u{FE59}'..='\u{FE5E}'
                | '\u{FF08}'..='\u{FF63}' => BRACKET,
                _ => NEUTRAL,
            }
        };
        match kind {
            NEUTRAL => {}
            LETTER => return left,
            BRACKET => left = Strong::Paragraph,
            LINE => return Strong::Paragraph,
            _ => return Strong::Other,
        }
        room -= 1;
        if room == 0 {
            return Strong::Other;
        }
    }
    Strong::Paragraph
}

/// Whether the outer edge of this padding adds a break. Look back only
/// to a safe split, skipping the other spacers of nested or adjacent spans.
fn padding_break(
    s: &str,
    pads: &[(usize, u32)],
    i: usize,
    edge: usize,
    edges: &mut PaddingEdges,
) -> bool {
    use unicode_linebreak::{
        BreakClass::{
            After, CombiningMark, ComplexContext, Contingent, HebrewLetter, Hyphen,
            RegionalIndicator, Space, WordJoiner, ZeroWidthJoiner,
        },
        break_property,
    };
    let byte = pads[i].0;
    let right = byte + PADDING_PAIR;
    // ASCII letters on both sides, as in most text: no other padding stands
    // between them, and nothing breaks them apart.
    let ascii = |at: usize| s.as_bytes().get(at).is_some_and(u8::is_ascii_alphabetic);
    if ascii(byte.wrapping_sub(1)) && ascii(right) {
        return true;
    }
    let class = |c: char| break_property(c as u32);
    let last = i > 0 && pads[i - 1].0 + PADDING_PAIR == byte;
    let next = pads.get(i + 1).is_some_and(|p| p.0 == right);
    let (mut start, mut end) = (byte, right);
    if !last && !next {
        edges.run = i..i + 1;
    } else {
        // The inner joiner of a pair right beside this edge holds it.
        let glue = PADDING_GLUE.len_utf8();
        if last && edge == byte && s[byte - glue..].starts_with(PADDING_GLUE)
            || next && edge == right && s[right..].starts_with(PADDING_GLUE)
        {
            return false;
        }
        // The spacers right beside each other around this one.
        let run = &mut edges.run;
        if !run.contains(&i) {
            *run = i..i + 1;
            while run.start > 0 && pads[run.start - 1].0 + PADDING_PAIR == pads[run.start].0 {
                run.start -= 1;
            }
            while pads
                .get(run.end)
                .is_some_and(|p| p.0 == pads[run.end - 1].0 + PADDING_PAIR)
            {
                run.end += 1;
            }
        }
        start = pads[run.start].0;
        end = pads[run.end - 1].0 + PADDING_PAIR;
    }
    let before = &s[..start];
    let (Some(a), Some(b)) = (before.chars().next_back(), s[end..].chars().next()) else {
        return false;
    };
    let (sides, a, b) = ((a, b), class(a), class(b));
    // No dictionary here: the platform knows whether a word goes on.
    if a == ComplexContext && b == ComplexContext {
        return false;
    }
    let has = |classes: u64, class| classes >> class as u8 & 1 != 0;
    // The character outside the padding already holds the attachment.
    if (edge == start && has(HOLDS_PADDING_AFTER, a))
        || (edge == end && has(HOLDS_PADDING_BEFORE, b))
    {
        return false;
    }
    let by_class = match a {
        CombiningMark | Space => false,
        RegionalIndicator => b != RegionalIndicator,
        // A Hebrew letter before it counts (LB21a), also behind marks.
        Hyphen | After => before.chars().rev().nth(1).is_none_or(|c| {
            !matches!(
                class(c),
                HebrewLetter | CombiningMark | ZeroWidthJoiner | WordJoiner | Contingent
            )
        }),
        _ => true,
    };
    if by_class {
        return has(HOLDS[a as usize], b)
            && joiner_hides(s, pads, (start, sides.0), (end, sides.1), edges);
    }
    breaks_differ(s, pads, edge, sides.1, edges)
        && joiner_hides(s, pads, (start, sides.0), (end, sides.1), edges)
}

/// Whether the text breaks at `edge` with the padding of `edges.run`, and not
/// before `after`, the character behind it, without any padding. Apart from
/// [`padding_break`], which few texts leave for this.
#[inline(never)]
fn breaks_differ(
    s: &str,
    pads: &[(usize, u32)],
    edge: usize,
    after: char,
    edges: &mut PaddingEdges,
) -> bool {
    use unicode_linebreak::{linebreaks, split_at_safe};
    let (_, left) = split_at_safe(&s[..edge]);
    let next = s[edge..].chars().next().expect("inside the paragraph");
    let padded = &s[edge - left.len()..edge + next.len_utf8()];
    if !linebreaks(padded).any(|(at, _)| at == left.len()) {
        return false;
    }
    let plain = &mut edges.plain;
    plain.clear();
    for j in (0..=edges.run.start).rev() {
        let start = if j == 0 {
            0
        } else {
            pads[j - 1].0 + PADDING_PAIR
        };
        let (rest, tail) = split_at_safe(&s[start..pads[j].0]);
        plain.insert_str(0, tail);
        if j == 0 || !rest.is_empty() || !split_at_safe(plain).0.is_empty() {
            break;
        }
    }
    let at = plain.len();
    plain.push(after);
    !linebreaks(plain).any(|(i, _)| i == at)
}

impl AttributedText {
    /// Puts the padding attachments of the finished paragraph that would
    /// split a word on U+2060 in place of U+FFFC. Both characters take three
    /// bytes and one UTF-16 unit, so no offset moves.
    #[inline(never)]
    pub(crate) fn join_padding(&mut self, pads: &[(usize, u32)], spacers: &mut Vec<u32>) {
        spacers.clear();
        spacers.reserve(pads.len() * 2);
        // Where the last edge was: a span's end and the next one's start
        // right after it share one, which the first of them holds.
        let mut last = 0;
        let mut edges = PaddingEdges {
            right_to_left: if self.rtl {
                Some(true)
            } else {
                self.writing_direction
            },
            ..PaddingEdges::default()
        };
        for (i, &(byte, unit)) in pads.iter().enumerate() {
            spacers.push(unit);
            spacers.push(unit + 1);
            let opens = self.text[byte..].starts_with(ATTACHMENT_CHAR);
            let edge = if opens { byte } else { byte + PADDING_PAIR };
            let shared = std::mem::replace(&mut last, edge) == edge;
            if !shared
                && edge < self.text.len()
                && self.text.as_bytes()[edge - 1] != b' '
                && self.text.as_bytes()[edge] != b' '
                && !self.no_wrap
                && padding_break(&self.text, pads, i, edge, &mut edges)
            {
                let at = if opens {
                    byte
                } else {
                    byte + PADDING_GLUE.len_utf8()
                };
                let placeholder = at..at + ATTACHMENT_CHAR.len_utf8();
                debug_assert!(self.text[placeholder.clone()].starts_with(ATTACHMENT_CHAR));
                // SAFETY: one whole character gives way to another of as
                // many bytes, so the text stays UTF-8.
                unsafe {
                    PADDING_GLUE.encode_utf8(&mut self.text.as_bytes_mut()[placeholder]);
                }
            }
        }
    }

    /// Whether the text was made selectable (`userSelect: "text"`, `select-text`).
    pub fn is_selectable(&self) -> bool {
        self.selectable == Some(true)
    }

    /// Whether a span has a background ([`TextBackground`]).
    pub fn has_backgrounds(&self) -> bool {
        self.spans.iter().any(|s| s.style.background.is_some())
    }

    /// The explicit root strut, or the first span's style for a directly
    /// constructed text without one (the platform engines' historic input).
    #[doc(hidden)]
    pub fn paragraph_strut_or_first(&self) -> ResolvedTextStyle {
        self.paragraph_strut.unwrap_or_else(|| {
            self.spans
                .first()
                .map_or_else(ResolvedTextStyle::default, |s| s.style)
        })
    }

    /// Whether the root struts reserve the same line box. The reused style
    /// is plumbing for a zero-width inline box: colors, decorations,
    /// transforms and letter spacing change nothing of it.
    #[inline]
    fn paragraph_strut_layout_eq(&self, other: &Self) -> bool {
        let (a, b) = (
            self.paragraph_strut_or_first(),
            other.paragraph_strut_or_first(),
        );
        a.font_size == b.font_size
            && a.font_weight == b.font_weight
            && a.line_height == b.line_height
            && a.font_family == b.font_family
            && a.italic == b.italic
            && a.font_variant == b.font_variant
            && a.font_feature_settings == b.font_feature_settings
            && a.font_variation_settings == b.font_variation_settings
    }

    /// The largest clamped font size across spans (`14 pt` when empty) and
    /// the tallest [`ResolvedTextStyle::approx_line_height`] across spans,
    /// shared by [`ApproxTextEngine`] and offscreen text estimates.
    pub(crate) fn approx_metrics(&self) -> (Points, Points) {
        if self.spans.is_empty() {
            let font = px(14.0);
            return (font, font * 1.2);
        }
        self.spans.iter().fold(
            (Points::ZERO, self.paragraph_strut_or_first().line_height),
            |(font, line), span| {
                let s = &span.style;
                (
                    font.max(s.font_size.max(px(1.0))),
                    line.max(s.approx_line_height()),
                )
            },
        )
    }

    /// The color every character is drawn in, decoration lines included,
    /// if there is one (`None` for several, or no text): what a transition
    /// of the text's color animates ([`crate::transition::recolor`]).
    pub fn uniform_color(&self) -> Option<Color> {
        let color = self.spans.first()?.style.color;
        self.spans
            .iter()
            .all(|s| {
                // A transition would draw a hidden run in its color.
                !s.style.hidden
                    && s.style.color == color
                    && (s.style.decoration.is_none()
                        || s.style.decoration_color.is_none_or(|c| c == color))
            })
            .then_some(color)
    }

    /// Whether a run is hidden ([`ResolvedTextStyle::hidden`]).
    pub fn has_hidden(&self) -> bool {
        self.spans.iter().any(|s| s.style.hidden)
    }

    /// The text a screen reader reads: all of it but its hidden runs
    /// ([`ResolvedTextStyle::hidden`]); borrowed when none is.
    ///
    /// Empty attachments (no height: a span's padding) are no content and
    /// are left out too.
    pub fn visible_text(&self) -> std::borrow::Cow<'_, str> {
        let spacers = self.attachments.iter().any(|a| a.height <= Points::ZERO);
        if !self.has_hidden() && !spacers {
            return std::borrow::Cow::Borrowed(&self.text);
        }
        let mut out = String::with_capacity(self.text.len());
        let mut attachments = self.attachments.iter().peekable();
        self.each_shown(0..self.len_utf16(), |s, mut at| {
            let mut start = 0;
            for (i, c) in s.char_indices() {
                if c == ATTACHMENT_CHAR {
                    while attachments.next_if(|a| a.index < at).is_some() {}
                    if attachments
                        .next_if(|a| a.index == at)
                        .is_some_and(|a| a.height <= Points::ZERO)
                    {
                        out.push_str(&s[start..i]);
                        start = i + c.len_utf8();
                    }
                }
                at += c.len_utf16() as u32;
            }
            out.push_str(&s[start..]);
        });
        std::borrow::Cow::Owned(out)
    }

    /// The characters of the UTF-16 range `range` as a copy gives them:
    /// an attachment as its copy text ([`Self::copy_texts`]), or nothing
    /// without one (its placeholder, [`ATTACHMENT_CHAR`], is left out), and
    /// without hidden runs ([`ResolvedTextStyle::hidden`]). The range is
    /// clamped to the text; offsets inside a surrogate pair round down.
    pub fn copied_text(&self, range: Range<u32>) -> String {
        if self.copy_texts.is_empty() {
            return self.text_without_attachments(range);
        }
        let mut out = String::new();
        let mut copies = self.copy_texts.iter().peekable();
        self.each_shown(range, |s, mut at| {
            for c in s.chars() {
                if c == ATTACHMENT_CHAR {
                    while copies.next_if(|t| t.index < at).is_some() {}
                    if let Some(copy) = copies.next_if(|t| t.index == at) {
                        out.push_str(&copy.text);
                    }
                } else {
                    out.push(c);
                }
                at += c.len_utf16() as u32;
            }
        });
        out
    }

    /// The UTF-16 length of [`Self::copied_text`] for `range`, without
    /// allocating an intermediate `String`.
    pub(crate) fn copied_utf16_len(&self, range: Range<u32>) -> u32 {
        if range.start >= range.end {
            return 0;
        }
        if !self.has_hidden() && self.copy_texts.is_empty() && !self.has_padding() {
            if self.text.is_ascii() {
                let len = self.text.len() as u32;
                let end = range.end.min(len);
                let start = range.start.min(end);
                return end - start;
            }
            let mut total = 0u32;
            let mut at = 0u32;
            for c in self.text.chars() {
                let width = c.len_utf16() as u32;
                let next = at + width;
                if next > range.end {
                    break;
                }
                if next > range.start && c != ATTACHMENT_CHAR {
                    total += width;
                }
                at = next;
            }
            return total;
        }
        let mut total = 0u32;
        if self.copy_texts.is_empty() {
            self.each_shown(range, |s, _| {
                total += if s.is_ascii() {
                    s.len() as u32
                } else {
                    s.chars()
                        .filter(|&c| c != ATTACHMENT_CHAR)
                        .map(|c| c.len_utf16() as u32)
                        .sum::<u32>()
                };
            });
            return total;
        }
        let mut copies = self.copy_texts.iter().peekable();
        self.each_shown(range, |s, mut at| {
            for c in s.chars() {
                if c == ATTACHMENT_CHAR {
                    while copies.next_if(|t| t.index < at).is_some() {}
                    if let Some(copy) = copies.next_if(|t| t.index == at) {
                        total += utf16_len(&copy.text);
                    }
                } else {
                    total += c.len_utf16() as u32;
                }
                at += c.len_utf16() as u32;
            }
        });
        total
    }

    /// Whether a copy of `other` gives the same characters
    /// ([`Self::copied_text`]).
    pub(crate) fn same_copy(&self, other: &Self) -> bool {
        self.text == other.text
            && self.selectable == other.selectable
            && self.copy_texts == other.copy_texts
            && !self.has_hidden()
            && !other.has_hidden()
    }

    /// Whether some run is bold, italic or a link: else
    /// [`Self::copied_html`] is the plain text, escaped.
    pub(crate) fn may_format_copy(&self) -> bool {
        !self.links.is_empty()
            || self
                .spans
                .iter()
                .any(|s| s.style.font_weight >= 600 || s.style.italic)
    }

    /// The characters of the UTF-16 range `range` as an HTML fragment, for
    /// the `text/html` flavor of a copy: the characters
    /// [`Self::copied_text`] gives, escaped, with bold runs (weight 600 or
    /// more) in `<b>`, italic ones in `<i>`, links with an `href`
    /// ([`Self::link_hrefs`]) in `<a href>` and line breaks as `<br>`.
    /// The second value is whether any run was bold, italic or a link:
    /// without one the fragment is the plain text, escaped. Hidden, as
    /// `link_hrefs` is: only the platforms' copy reads it.
    #[doc(hidden)]
    pub fn copied_html(&self, range: Range<u32>) -> (String, bool) {
        #[derive(Clone, Copy, PartialEq)]
        struct Format<'a> {
            href: Option<&'a str>,
            bold: bool,
            italic: bool,
        }
        fn close(out: &mut String, f: Format<'_>) {
            if f.italic {
                out.push_str("</i>");
            }
            if f.bold {
                out.push_str("</b>");
            }
            if f.href.is_some() {
                out.push_str("</a>");
            }
        }
        fn open(out: &mut String, f: Format<'_>) {
            if let Some(href) = f.href {
                out.push_str("<a href=\"");
                escape_html(out, href);
                out.push_str("\">");
            }
            if f.bold {
                out.push_str("<b>");
            }
            if f.italic {
                out.push_str("<i>");
            }
        }
        let plain = Format {
            href: None,
            bold: false,
            italic: false,
        };
        let mut out = String::new();
        let mut formatted = false;
        let mut current = plain;
        let mut copies = self.copy_texts.iter().peekable();
        let mut piece = String::new();
        self.each_shown(range, |s, mut at| {
            for c in s.chars() {
                let format = match self.span_at(at) {
                    Some(span) => Format {
                        href: self
                            .links
                            .iter()
                            .enumerate()
                            .filter(|(_, l)| at >= l.start && at < l.end)
                            .filter_map(|(n, l)| Some((l.end - l.start, self.link_href(n)?)))
                            .min_by_key(|&(len, _)| len)
                            .map(|(_, href)| href),
                        bold: span.style.font_weight >= 600,
                        italic: span.style.italic,
                    },
                    None => plain,
                };
                piece.clear();
                if c == ATTACHMENT_CHAR {
                    while copies.next_if(|t| t.index < at).is_some() {}
                    if let Some(copy) = copies.next_if(|t| t.index == at) {
                        piece.push_str(&copy.text);
                    }
                } else {
                    piece.push(c);
                }
                at += c.len_utf16() as u32;
                if piece.is_empty() {
                    continue;
                }
                if format != current {
                    close(&mut out, current);
                    open(&mut out, format);
                    current = format;
                    formatted |= format != plain;
                }
                for line in piece.split_inclusive('\n') {
                    match line.strip_suffix('\n') {
                        Some(line) => {
                            escape_html(&mut out, line);
                            out.push_str("<br>");
                        }
                        None => escape_html(&mut out, line),
                    }
                }
            }
        });
        close(&mut out, current);
        (out, formatted)
    }

    /// The characters of the UTF-16 range `range` without attachments'
    /// placeholders ([`ATTACHMENT_CHAR`], whatever they copy as) and
    /// hidden runs: the text's own characters, as accessibility reads them
    /// beside the inline views it reads on their own. Clamped as
    /// [`Self::copied_text`].
    pub fn text_without_attachments(&self, range: Range<u32>) -> String {
        let mut out = String::new();
        self.each_shown(range, |s, _| {
            out.extend(s.chars().filter(|&c| c != ATTACHMENT_CHAR));
        });
        out
    }

    /// Calls `f` with each piece of `range` (UTF-16 units) that no hidden
    /// run covers, in order, and the offset it starts at. Characters past
    /// the runs (a text built without them) count as shown.
    fn each_shown(&self, range: Range<u32>, mut f: impl FnMut(&str, u32)) {
        if self.has_padding() {
            // The glue of span padding is no content either.
            self.each_shown_run(range, |s, at| self.each_unglued(s, at, &mut f));
        } else {
            self.each_shown_run(range, f);
        }
    }

    /// Whether an empty attachment pads a span ([`PADDING_GLUE`]).
    fn has_padding(&self) -> bool {
        self.attachments.iter().any(|a| a.height <= Points::ZERO)
    }

    /// Whether the character `c` at UTF-16 offset `at` is the glue of a
    /// span's padding: a U+2060 WORD JOINER beside an empty attachment, or
    /// one standing for it where the padding is inside a word. Like the
    /// other spacers, it is no content: copies and what screen readers read
    /// ([`Self::visible_text`], [`Self::text_without_attachments`]) leave
    /// it out, and a platform mapping offsets in those back into the text
    /// skips it.
    #[doc(hidden)]
    pub fn is_padding_glue(&self, at: u32, c: char) -> bool {
        let empty = |index: u32| {
            self.attachments
                .binary_search_by_key(&index, |a| a.index)
                .is_ok_and(|i| self.attachments[i].height <= Points::ZERO)
        };
        c == PADDING_GLUE && (at.checked_sub(1).is_some_and(empty) || empty(at + 1) || empty(at))
    }

    /// Calls `f` with the pieces of `s` (at UTF-16 offset `at`) between
    /// the glue of spans' padding.
    fn each_unglued(&self, s: &str, mut at: u32, f: &mut impl FnMut(&str, u32)) {
        let (mut start, mut start_at) = (0, at);
        for (i, c) in s.char_indices() {
            let width = c.len_utf16() as u32;
            if self.is_padding_glue(at, c) {
                if i > start {
                    f(&s[start..i], start_at);
                }
                (start, start_at) = (i + c.len_utf8(), at + width);
            }
            at += width;
        }
        if start < s.len() {
            f(&s[start..], start_at);
        }
    }

    /// [`Self::each_shown`], glue included.
    fn each_shown_run(&self, range: Range<u32>, mut f: impl FnMut(&str, u32)) {
        let end = range.end.min(self.len_utf16().max(utf16_len(&self.text)));
        let (mut byte, mut at) = seek(&self.text, 0, 0, range.start.min(end));
        // The first span ending after `at`.
        let mut spans = self.spans[self.spans.partition_point(|s| s.end <= at)..].iter();
        while at < end {
            let (to, hidden) = match spans.next() {
                Some(s) => (s.end.min(end), s.style.hidden),
                None => (end, false),
            };
            let (next, reached) = seek(&self.text, byte, at, to);
            if !hidden {
                f(&self.text[byte..next], at);
            }
            if reached == at {
                break;
            }
            (byte, at) = (next, reached);
        }
    }

    /// The span containing the UTF-16 offset `index` (the last one past the
    /// end).
    pub fn span_at(&self, index: u32) -> Option<&TextSpan> {
        let i = self.spans.partition_point(|s| s.end <= index);
        self.spans.get(i.min(self.spans.len().saturating_sub(1)))
    }

    /// The pieces of the UTF-16 range `range` that no hidden run covers
    /// ([`ResolvedTextStyle::hidden`]), in order: where a selection's
    /// highlight is drawn. The whole range when no run is hidden.
    pub fn visible_ranges(&self, range: Range<u32>) -> Vec<Range<u32>> {
        if !self.has_hidden() {
            return vec![range];
        }
        let mut out: Vec<Range<u32>> = Vec::new();
        let mut at = range.start;
        let first = self.spans.partition_point(|s| s.end <= at);
        for s in &self.spans[first..] {
            if at >= range.end {
                break;
            }
            let to = s.end.min(range.end);
            if !s.style.hidden && to > at {
                match out.last_mut() {
                    Some(last) if last.end == at => last.end = to,
                    _ => out.push(at..to),
                }
            }
            at = at.max(to);
        }
        // Characters past the runs count as shown.
        if at < range.end {
            match out.last_mut() {
                Some(last) if last.end == at => last.end = range.end,
                _ => out.push(at..range.end),
            }
        }
        out
    }

    /// Whether the character at the UTF-16 offset `index` is in a hidden
    /// run ([`ResolvedTextStyle::hidden`]): nothing of it is drawn.
    pub fn hidden_at(&self, index: u32) -> bool {
        self.span_at(index).is_some_and(|s| s.style.hidden)
    }

    /// The background of the character at the UTF-16 offset `index`.
    pub fn background_at(&self, index: u32) -> Option<TextBackground> {
        self.span_at(index)?.style.background
    }

    /// Length of the text so far, in UTF-16 units.
    pub fn len_utf16(&self) -> u32 {
        self.spans.last().map_or(0, |s| s.end)
    }

    /// The innermost link containing the UTF-16 offset `index`.
    pub fn link_at(&self, index: u32) -> Option<&TextLink> {
        self.links
            .iter()
            .filter(|l| index >= l.start && index < l.end)
            .min_by_key(|l| l.end - l.start)
    }

    /// Where link `link` (its index in [`Self::links`]) goes, when its
    /// span has an `href` (`link_hrefs`). Hidden, as that field is.
    #[doc(hidden)]
    pub fn link_href(&self, link: usize) -> Option<&str> {
        self.link_hrefs
            .iter()
            .find(|h| h.link as usize == link)
            .map(|h| &*h.href)
    }

    /// Appends an attachment of `size` on the baseline.
    pub fn push_attachment(&mut self, size: Size<Points>, style: ResolvedTextStyle) {
        let index = self.len_utf16();
        self.push(ATTACHMENT_CHAR.encode_utf8(&mut [0; 3]), style);
        self.attachments.push(TextAttachment {
            index,
            width: size.width,
            height: size.height,
        });
    }

    /// The attachment of a span's padding, with its joiner on the inner side.
    pub(crate) fn push_padding(&mut self, width: f32, start: bool, style: ResolvedTextStyle) {
        let index = self.len_utf16() + u32::from(!start);
        self.push_run(
            if start {
                "\u{fffc}\u{2060}"
            } else {
                "\u{2060}\u{fffc}"
            },
            style,
        );
        self.attachments.push(TextAttachment {
            index,
            width: Points(width),
            height: Points::ZERO,
        });
    }

    /// Appends `s` with `style`, merging with the previous run when the
    /// style is identical. Italic text keeps its color emoji upright, in
    /// runs of their own.
    pub fn push(&mut self, s: &str, style: ResolvedTextStyle) {
        if s.is_empty() {
            return;
        }
        let s = &*style.transform.apply(s);
        if !style.italic || s.is_ascii() {
            self.push_run(s, style);
            return;
        }
        // Emoji fonts have no italic face: Chrome and Android slant them,
        // WebKit and CoreText keep them upright, as every platform does here.
        let upright = ResolvedTextStyle {
            italic: false,
            ..style
        };
        let (mut run, mut at) = (0, 0);
        while at < s.len() {
            let end = crate::text_edit::next_cluster(s, at);
            if is_emoji_presentation(&s[at..end]) {
                self.push_run(&s[run..at], style);
                self.push_run(&s[at..end], upright);
                run = end;
            }
            at = end;
        }
        self.push_run(&s[run..], style);
    }

    fn push_run(&mut self, s: &str, style: ResolvedTextStyle) {
        if s.is_empty() {
            return;
        }
        let len = s.encode_utf16().count() as u32;
        self.text.push_str(s);
        match self.spans.last_mut() {
            Some(last) if last.style == style => last.end += len,
            last => {
                let start = last.map_or(0, |l| l.end);
                self.spans.push(TextSpan {
                    start,
                    end: start + len,
                    style,
                });
            }
        }
    }

    /// Whether the two texts differ at most in their spans' colors (text,
    /// decoration and background), which of them are hidden
    /// ([`ResolvedTextStyle::hidden`]) and metadata (test ids, copy texts,
    /// links' hrefs): the same characters in the same styles but for those,
    /// wherever the spans begin and end (neighbors that take the same color
    /// merge into one span).
    pub(crate) fn same_but_colors(&self, other: &Self) -> bool {
        // Enumerating the fields makes additions revisit this comparison.
        let Self {
            text,
            spans,
            paragraph_strut: _,
            align,
            max_lines,
            ellipsize,
            no_wrap,
            shadow,
            links,
            writing_direction,
            rtl,
            locale,
            selectable,
            selection_color,
            attachments,
            test_ids: _,
            copy_texts: _,
            link_hrefs: _,
        } = self;
        text == &other.text
            && self.paragraph_strut_layout_eq(other)
            && align == &other.align
            && max_lines == &other.max_lines
            && ellipsize == &other.ellipsize
            && no_wrap == &other.no_wrap
            && shadow == &other.shadow
            && links == &other.links
            && writing_direction == &other.writing_direction
            && rtl == &other.rtl
            && locale == &other.locale
            && selectable == &other.selectable
            && selection_color == &other.selection_color
            && attachments == &other.attachments
            && spans_same_but_colors(spans, &other.spans)
    }

    /// The characters (UTF-16 offsets; ascending, apart) drawn otherwise in
    /// `other`, when the two texts differ at most in colors, hidden runs
    /// and test metadata, as the core's colors-only path allows; `None`
    /// when they differ in anything else. A platform that draws colors from
    /// the text and keeps the layout redraws only where these lie.
    pub fn recolored_ranges(&self, other: &Self) -> Option<Vec<std::ops::Range<u32>>> {
        if !self.same_but_colors(other) {
            return None;
        }
        let mut out: Vec<std::ops::Range<u32>> = Vec::new();
        // Both cover the string end to end (`same_but_colors`): walk the
        // pieces where they overlap.
        let (mut a, mut b) = (self.spans.iter().peekable(), other.spans.iter().peekable());
        while let (Some(x), Some(y)) = (a.peek(), b.peek()) {
            let (start, end) = (x.start.max(y.start), x.end.min(y.end));
            if start < end && x.style != y.style {
                match out.last_mut() {
                    Some(last) if last.end >= start => last.end = last.end.max(end),
                    _ => out.push(start..end),
                }
            }
            match x.end.cmp(&y.end) {
                std::cmp::Ordering::Less => {
                    a.next();
                }
                std::cmp::Ordering::Greater => {
                    b.next();
                }
                std::cmp::Ordering::Equal => {
                    a.next();
                    b.next();
                }
            }
        }
        Some(out)
    }

    /// Whether the two texts have the same metadata: what
    /// [`Self::rendering_eq`] leaves out (test ids, copy texts, links'
    /// hrefs).
    pub(crate) fn metadata_eq(&self, other: &Self) -> bool {
        self.test_ids == other.test_ids
            && self.copy_texts == other.copy_texts
            && self.link_hrefs == other.link_hrefs
    }

    /// Takes `other`'s metadata ([`Self::metadata_eq`]), keeping what is
    /// drawn: a fitted text's scaled spans mounted again with new metadata.
    pub(crate) fn set_metadata(&mut self, other: &Self) {
        self.test_ids = other.test_ids.clone();
        self.copy_texts = other.copy_texts.clone();
        self.link_hrefs = other.link_hrefs.clone();
    }

    /// Equality of the content the platform draws, excluding metadata (test
    /// ids, copy texts, links' hrefs).
    pub(crate) fn rendering_eq(&self, other: &Self) -> bool {
        // Enumerating the fields makes additions revisit this comparison.
        let Self {
            text,
            spans,
            paragraph_strut: _,
            align,
            max_lines,
            ellipsize,
            no_wrap,
            shadow,
            links,
            writing_direction,
            rtl,
            locale,
            selectable,
            selection_color,
            attachments,
            // Metadata: `metadata_eq` and `set_metadata` take these.
            test_ids: _,
            copy_texts: _,
            link_hrefs: _,
        } = self;
        text == &other.text
            && spans == &other.spans
            && self.paragraph_strut_layout_eq(other)
            && align == &other.align
            && max_lines == &other.max_lines
            && ellipsize == &other.ellipsize
            && no_wrap == &other.no_wrap
            && shadow == &other.shadow
            && links == &other.links
            && writing_direction == &other.writing_direction
            && rtl == &other.rtl
            && locale == &other.locale
            && selectable == &other.selectable
            && selection_color == &other.selection_color
            && attachments == &other.attachments
    }

    /// True if both texts lay out identically: same characters, runs,
    /// metrics and alignment. Decorative attributes (colors) are ignored.
    pub fn layout_eq(&self, other: &Self) -> bool {
        self.layout_eq_for(other, false)
    }

    /// Like [`Self::layout_eq`], coalescing contiguous non-empty spans whose
    /// layout metrics match when `merge_paint_spans` is `true`
    /// ([`TextEngine::shapes_across_paint_spans`]).
    pub(crate) fn layout_eq_for(&self, other: &Self, merge_paint_spans: bool) -> bool {
        let spans_eq = if merge_paint_spans {
            spans_layout_eq(&self.spans, &other.spans)
        } else {
            self.spans.len() == other.spans.len()
                && self.spans.iter().zip(&other.spans).all(|(a, b)| {
                    a.start == b.start && a.end == b.end && a.style.layout_eq(&b.style)
                })
        };
        self.align == other.align
            && self.paragraph_strut_layout_eq(other)
            && self.writing_direction == other.writing_direction
            && self.rtl == other.rtl
            && self.locale == other.locale
            && self.max_lines == other.max_lines
            && self.ellipsize == other.ellipsize
            && self.no_wrap == other.no_wrap
            && self.text == other.text
            && self.attachments == other.attachments
            && spans_eq
    }

    /// A 64-bit hash of everything [`AttributedText::layout_eq`] compares.
    /// SipHash (not Fx): it keys a cache without a full equality check.
    pub fn layout_hash(&self) -> u64 {
        self.layout_hash_for(false)
    }

    /// Like [`Self::layout_hash`], matching [`Self::layout_eq_for`].
    pub(crate) fn layout_hash_for(&self, merge_paint_spans: bool) -> u64 {
        let mut h = std::hash::DefaultHasher::new();
        self.text.hash(&mut h);
        let strut = self.paragraph_strut_or_first();
        // Pack fixed scalar metadata into `u64` words to avoid dozens of small
        // SipHash writes on every text update while keeping full 64-bit SipHash
        // collision resistance.
        let header0 = (u64::from(points_bits(strut.line_height)) << 32)
            | u64::from(points_bits(strut.font_size));
        let dir_bits: u64 = match self.writing_direction {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        };
        let extra_strut = strut.font_family.is_some()
            || self.locale.is_some()
            || strut.font_feature_settings != Default::default()
            || strut.font_variation_settings != Default::default();
        let header1 = u64::from(strut.font_weight)
            | (u64::from(strut.italic) << 16)
            | (u64::from(strut.font_variant.0) << 17)
            | (u64::from(self.align as u8) << 25)
            | (dir_bits << 28)
            | (u64::from(self.rtl) << 30)
            | (u64::from(self.no_wrap) << 31)
            | (u64::from(self.ellipsize as u8) << 32)
            | (u64::from(extra_strut) << 35);
        let header2 = u64::from(self.max_lines);
        h.write_u64(header0);
        h.write_u64(header1);
        h.write_u64(header2);
        if extra_strut {
            (
                strut.font_family,
                self.locale,
                strut.font_feature_settings,
                strut.font_variation_settings,
            )
                .hash(&mut h);
        }
        let hash_run =
            |h: &mut std::hash::DefaultHasher, start: u32, end: u32, style: &ResolvedTextStyle| {
                let extra = style.font_family.is_some()
                    || style.font_feature_settings != Default::default()
                    || style.font_variation_settings != Default::default();
                let w0 = (u64::from(start) << 32) | u64::from(end);
                let w1 = (u64::from(points_bits(style.font_size)) << 32)
                    | u64::from(points_bits(style.line_height));
                let w2 = (u64::from(points_bits(style.letter_spacing)) << 32)
                    | u64::from(points_bits(style.baseline_shift));
                let w3 = u64::from(style.font_weight)
                    | (u64::from(style.italic) << 16)
                    | (u64::from(style.font_variant.0) << 17)
                    | (u64::from(extra) << 25);
                h.write_u64(w0);
                h.write_u64(w1);
                h.write_u64(w2);
                h.write_u64(w3);
                if extra {
                    (
                        style.font_family,
                        style.font_feature_settings,
                        style.font_variation_settings,
                    )
                        .hash(h);
                }
            };
        if merge_paint_spans {
            for (start, end, style) in layout_runs(&self.spans) {
                hash_run(&mut h, start, end, style);
            }
        } else {
            h.write_usize(self.spans.len());
            for span in &self.spans {
                hash_run(&mut h, span.start, span.end, &span.style);
            }
        }
        for a in &self.attachments {
            h.write_u64((u64::from(a.index) << 32) | u64::from(points_bits(a.width)));
            h.write_u32(points_bits(a.height));
        }
        h.finish()
    }
}

/// Maximal contiguous runs of `spans` with the same layout metrics
/// ([`ResolvedTextStyle::layout_eq`]), skipping empty spans: runs split
/// only by colors, decorations, backgrounds or `hidden` coalesce.
fn layout_runs(spans: &[TextSpan]) -> impl Iterator<Item = (u32, u32, &ResolvedTextStyle)> {
    let mut iter = spans.iter().filter(|s| s.start < s.end).peekable();
    std::iter::from_fn(move || {
        let first = iter.next()?;
        let mut end = first.end;
        while let Some(next) = iter.next_if(|s| s.start == end && first.style.layout_eq(&s.style)) {
            end = next.end;
        }
        Some((first.start, end, &first.style))
    })
}

/// Whether two span lists cover the same characters with the same layout
/// metrics ([`layout_runs`]).
fn spans_layout_eq(a: &[TextSpan], b: &[TextSpan]) -> bool {
    let (mut a, mut b) = (layout_runs(a), layout_runs(b));
    loop {
        match (a.next(), b.next()) {
            (None, None) => return true,
            (Some((a_start, a_end, a_style)), Some((b_start, b_end, b_style)))
                if a_start == b_start && a_end == b_end && a_style.layout_eq(b_style) => {}
            _ => return false,
        }
    }
}

/// Bits of `v` for [`AttributedText::layout_hash`], collapsing `-0.0` and
/// `+0.0` as `Points`'s `PartialEq` does.
#[inline]
fn points_bits(v: Points) -> u32 {
    if v.0 == 0.0 { 0 } else { v.0.to_bits() }
}

/// An immutable, fully laid out text produced by a [`TextEngine`] on the
/// engine thread and drawn as-is by the platform on the UI thread, so text
/// is typeset exactly once.
#[derive(Clone)]
pub struct TextLayout(pub Arc<dyn Any + Send + Sync>);

impl TextLayout {
    /// Returns the platform layout object.
    pub fn downcast<T: Any>(&self) -> Option<&T> {
        self.0.downcast_ref()
    }
}

impl fmt::Debug for TextLayout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TextLayout")
    }
}

/// What a text block asks of its engine besides its characters, runs and
/// attachments: CSS's `text-indent`, and whatever a later release adds.
///
/// Passed to [`TextEngine::prepare_with`]; an engine that does not opt into
/// that method lays the text out without them, as it did before.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub struct TextOptions {
    /// `textIndent`: how far the first line of each paragraph starts in
    /// from the leading edge, in points. `None` is no indent.
    ///
    /// CSS's `text-indent` also takes a negative value, which hangs the
    /// first line into the margin; the engines here cannot do that the
    /// same way on every platform (DirectWrite has no width to hang into,
    /// Pango indents the lines after the first instead, a terminal has no
    /// margin), so a value that is not positive is no indent, as
    /// [`Self::indent`] keeps it.
    pub indent: Option<Points>,
}

impl TextOptions {
    /// Sets [`Self::indent`], dropping a value that is not positive (or
    /// not finite): it would hang the first line, which no engine does the
    /// same way on every platform.
    #[must_use]
    pub fn indent(mut self, indent: impl Into<Option<Points>>) -> Self {
        self.indent = indent
            .into()
            .filter(|indent| indent.0.is_finite() && indent.0 > 0.0);
        self
    }
}

/// One text of a [`TextEngine::prepare_batch`]: what
/// [`TextEngine::prepare_with`] takes.
#[derive(Clone, Copy)]
pub struct PrepareRequest<'a> {
    /// The text.
    pub text: &'a AttributedText,
    /// How its attachments align.
    pub alignments: &'a AttachmentAlignments,
    /// The block's options.
    pub options: &'a TextOptions,
}

/// The platform text engine (CoreText, Android `StaticLayout`, ...).
///
/// All methods run on the engine thread, so implementations must not touch
/// UI-thread-only objects. The split mirrors how native text stacks work:
/// typesetting state is prepared once per content, measured at any number
/// of widths during layout, and finally laid out once at the final size.
pub trait TextEngine {
    /// Typesetting state for one content, reused across measurements
    /// (e.g. a `CTFramesetter`).
    type Prepared;

    /// Prepares `text` for measuring and layout.
    fn prepare(&self, text: &AttributedText) -> Self::Prepared;

    /// Prepares text with optional inline alignment. Existing engines retain
    /// baseline placement until they opt into this extension.
    fn prepare_aligned(
        &self,
        text: &AttributedText,
        alignments: &AttachmentAlignments,
    ) -> Self::Prepared {
        let _ = alignments;
        self.prepare(text)
    }

    /// Prepares text with the block's [`TextOptions`]. Existing engines keep
    /// their layout until they opt into this extension.
    fn prepare_with(
        &self,
        text: &AttributedText,
        alignments: &AttachmentAlignments,
        options: &TextOptions,
    ) -> Self::Prepared {
        let _ = options;
        self.prepare_aligned(text, alignments)
    }

    /// Prepares several texts, in order ([`Self::prepare_with`] each): the
    /// new texts of a layout, before it measures any, when the engine
    /// [`prepares_in_batches`](Self::prepares_in_batches). An engine whose
    /// preparation can run on several threads at once overrides it.
    fn prepare_batch(&self, texts: &[PrepareRequest<'_>]) -> Vec<Self::Prepared> {
        texts
            .iter()
            .map(|t| self.prepare_with(t.text, t.alignments, t.options))
            .collect()
    }

    /// Prepares several texts and optionally pre-measures each at a hinted
    /// maximum width (`widths[i]`), letting parallel engines run both shaping
    /// and line breaking across worker threads before layout.
    #[doc(hidden)]
    fn prepare_batch_for_widths(
        &self,
        texts: &[PrepareRequest<'_>],
        widths: &[Option<Points>],
    ) -> Vec<Self::Prepared> {
        let _ = widths;
        self.prepare_batch(texts)
    }

    /// Whether a layout prepares the texts it has never laid out all at
    /// once with [`Self::prepare_batch`] before measuring, rather than each
    /// on its first measurement. Worth it where preparing (shaping) is the
    /// bulk of a text's cost and can run in parallel.
    fn prepares_in_batches(&self) -> bool {
        false
    }

    /// Size of the prepared text with an optional maximum width.
    fn measure(&self, prepared: &Self::Prepared, max_width: Option<Points>) -> Size<Points>;

    /// Unrounded advance width of the prepared text laid out on one line.
    /// Engines that round the layout box in [`Self::measure`] can return the
    /// fractional width here so callers such as canvas `measureText` do not
    /// accumulate rounding across successive runs.
    fn measure_advance(&self, prepared: &Self::Prepared) -> Points {
        self.measure(prepared, None).width
    }

    /// How far below the text's top its first line's baseline is, laid out
    /// `width` wide: a flex container aligning by baseline
    /// (`align-items: baseline`) lines its items up by it, as CSS does. An
    /// engine that does not know gives `None`, and the text is aligned by
    /// its bottom edge, Taffy's fallback for a box without a baseline.
    fn first_baseline(&self, prepared: &Self::Prepared, width: Points) -> Option<Points> {
        let _ = (prepared, width);
        None
    }

    /// Whether a single-line input's intrinsic height depends only on its
    /// text style, including when a glyph comes from a fallback font.
    fn uniform_input_line_height(&self) -> bool {
        false
    }

    /// Whether the editable input's native text honors explicit OpenType
    /// features and variable font axes. If not, the core measures its value and field
    /// sample without them, while still allowing them on the placeholder.
    #[doc(hidden)]
    fn supports_input_font_features(&self) -> bool {
        true
    }

    /// Rounds a multiline input's explicit `lineHeight` to the platform's
    /// native line-height step so layout measurement matches what the native
    /// editor draws without per-line spans.
    #[doc(hidden)]
    fn round_input_line_height(&self, line_height: Points) -> Points {
        line_height
    }

    /// Whether each line takes all that fits and [`TextEngine::measure`]'s
    /// width is the widest line's: a maximum width between that width and
    /// the one measured then breaks the lines at the same places, so the
    /// core knows the size without typesetting. A window's resize changes
    /// the width of every text of a page on every size.
    fn breaks_lines_greedily(&self) -> bool {
        false
    }

    /// Whether the platform draws a text's colors from the
    /// [`AttributedText`] mounted with its layout, not from the
    /// typesetting state: the spans' text, decoration and background
    /// colors and which spans are hidden ([`ResolvedTextStyle::hidden`]),
    /// looked up by character when drawing. The prepared state and
    /// layouts then hold for any text that differs from theirs only in
    /// those (wherever its spans begin and end), so a change of colors or
    /// of what is hidden alone keeps them: no new typesetting, measurement
    /// or layout, only the new text mounted with the layout already drawn.
    fn draws_colors_from_text(&self) -> bool {
        false
    }

    /// Whether adjacent spans that differ only in paint attributes (colors,
    /// decorations, backgrounds and [`ResolvedTextStyle::hidden`]) shape and
    /// measure identically to a single merged span.
    ///
    /// Defaults to `false`, because engines that shape each span separately
    /// (such as the web DOM or platforms attaching metric spans per run) may
    /// produce a different advance across a span boundary. Engines that shape
    /// across paint-only boundaries can override this to `true` so visibility
    /// and color-only changes keep cached measurements.
    #[doc(hidden)]
    fn shapes_across_paint_spans(&self) -> bool {
        false
    }

    /// The final layout in a box of exactly `size`, for drawing.
    fn layout(&self, prepared: &Self::Prepared, size: Size<Points>) -> TextLayout;

    /// The lines of a final layout (`onTextLayout`); `text` is left empty
    /// (the core fills it in). Consecutive ranges meet at a soft wrap; a
    /// hard separator may end its line or occupy the gap before the next
    /// one.
    fn lines(&self, layout: &TextLayout) -> Vec<TextLine> {
        let _ = layout;
        Vec::new()
    }

    /// Where a final layout put the text's attachments, in order: the
    /// top left of each placeholder in the content box (y down), or `None`
    /// when it was cut off (lines past the limit, an ellipsis).
    fn attachments(&self, layout: &TextLayout) -> Vec<Option<Point<Points>>> {
        let _ = layout;
        Vec::new()
    }

    /// The caret position nearest `point` (content box, y down) in a final
    /// layout: on the line at that height (the first line above the text,
    /// the last below it), at the character edge nearest its x. A point
    /// past the end of a wrapped line gives the line's end with
    /// [`Affinity::Upstream`], so the caret stays on that line.
    ///
    /// The default estimates it from [`TextEngine::lines`], each line's
    /// characters spread evenly over its width; engines that know where
    /// their glyphs are override it.
    fn hit_test(&self, layout: &TextLayout, point: Point<Points>) -> TextPosition {
        estimate::hit_test(&self.lines(layout), point)
    }

    /// The caret at `position` in a final layout: a box of no width as high
    /// as its line (content box, y down), at the edge of the characters
    /// `position` stands between; `None` when the layout has no lines.
    ///
    /// The default estimates it from [`TextEngine::lines`], as
    /// [`TextEngine::hit_test`] does.
    fn caret_rect(&self, layout: &TextLayout, position: TextPosition) -> Option<Bounds<Points>> {
        estimate::caret_rect(&self.lines(layout), position)
    }

    /// Appends to `out` the boxes (content box, y down) that cover the
    /// characters of `range` (UTF-16 offsets), line high: per line, one box
    /// per stretch of adjacent characters (several where bidirectional text
    /// splits the range), and through the line's end where the range goes
    /// on past it. `out` is the caller's, so a selection drawn every frame
    /// reuses one buffer.
    ///
    /// The default estimates them from [`TextEngine::lines`], as
    /// [`TextEngine::hit_test`] does.
    fn range_rects(&self, layout: &TextLayout, range: Range<u32>, out: &mut Vec<Bounds<Points>>) {
        estimate::range_rects(&self.lines(layout), range, out);
    }

    /// Makes the font in `data` (TrueType / OpenType) available by its
    /// family name. Fonts are registered before the text using them is
    /// measured.
    fn register_font(&self, data: &[u8]) -> Result<(), String> {
        let _ = data;
        Err("this text engine does not support custom fonts".to_owned())
    }

    /// Registers a font directly from its file on disk, avoiding an in-memory
    /// read when the text engine supports file-backed loading.
    ///
    /// Engines that support file-backed loading invoke `resolve` to locate the
    /// font file on disk; byte-only engines inherit the default implementation
    /// and never call `resolve`.
    ///
    /// Returns `Ok(true)` if the font was registered from the resolved path (or
    /// was already registered), `Ok(false)` if the caller should fall back to
    /// reading the bytes and calling [`TextEngine::register_font`] (including
    /// when `resolve` returns `None`), or `Err` if file-backed registration
    /// failed.
    #[doc(hidden)]
    fn register_font_file(
        &self,
        resolve: &mut dyn FnMut() -> Option<std::path::PathBuf>,
    ) -> Result<bool, String> {
        let _ = resolve;
        Ok(false)
    }
}

/// A shared engine, e.g. one the core lays text out with and canvas
/// `measureText` measures with.
impl<T: TextEngine> TextEngine for std::rc::Rc<T> {
    type Prepared = T::Prepared;

    fn prepare(&self, text: &AttributedText) -> Self::Prepared {
        (**self).prepare(text)
    }

    fn prepare_aligned(
        &self,
        text: &AttributedText,
        alignments: &AttachmentAlignments,
    ) -> Self::Prepared {
        (**self).prepare_aligned(text, alignments)
    }

    fn prepare_with(
        &self,
        text: &AttributedText,
        alignments: &AttachmentAlignments,
        options: &TextOptions,
    ) -> Self::Prepared {
        (**self).prepare_with(text, alignments, options)
    }

    fn prepare_batch(&self, texts: &[PrepareRequest<'_>]) -> Vec<Self::Prepared> {
        (**self).prepare_batch(texts)
    }

    fn prepare_batch_for_widths(
        &self,
        texts: &[PrepareRequest<'_>],
        widths: &[Option<Points>],
    ) -> Vec<Self::Prepared> {
        (**self).prepare_batch_for_widths(texts, widths)
    }

    fn prepares_in_batches(&self) -> bool {
        (**self).prepares_in_batches()
    }

    fn breaks_lines_greedily(&self) -> bool {
        (**self).breaks_lines_greedily()
    }

    fn draws_colors_from_text(&self) -> bool {
        (**self).draws_colors_from_text()
    }

    fn shapes_across_paint_spans(&self) -> bool {
        (**self).shapes_across_paint_spans()
    }

    fn uniform_input_line_height(&self) -> bool {
        (**self).uniform_input_line_height()
    }

    fn supports_input_font_features(&self) -> bool {
        (**self).supports_input_font_features()
    }

    fn round_input_line_height(&self, line_height: Points) -> Points {
        (**self).round_input_line_height(line_height)
    }

    fn measure(&self, prepared: &Self::Prepared, max_width: Option<Points>) -> Size<Points> {
        (**self).measure(prepared, max_width)
    }

    fn measure_advance(&self, prepared: &Self::Prepared) -> Points {
        (**self).measure_advance(prepared)
    }

    fn first_baseline(&self, prepared: &Self::Prepared, width: Points) -> Option<Points> {
        (**self).first_baseline(prepared, width)
    }

    fn layout(&self, prepared: &Self::Prepared, size: Size<Points>) -> TextLayout {
        (**self).layout(prepared, size)
    }

    fn lines(&self, layout: &TextLayout) -> Vec<TextLine> {
        (**self).lines(layout)
    }

    fn attachments(&self, layout: &TextLayout) -> Vec<Option<Point<Points>>> {
        (**self).attachments(layout)
    }

    fn hit_test(&self, layout: &TextLayout, point: Point<Points>) -> TextPosition {
        (**self).hit_test(layout, point)
    }

    fn caret_rect(&self, layout: &TextLayout, position: TextPosition) -> Option<Bounds<Points>> {
        (**self).caret_rect(layout, position)
    }

    fn range_rects(&self, layout: &TextLayout, range: Range<u32>, out: &mut Vec<Bounds<Points>>) {
        (**self).range_rects(layout, range, out);
    }

    fn register_font(&self, data: &[u8]) -> Result<(), String> {
        (**self).register_font(data)
    }

    fn register_font_file(
        &self,
        resolve: &mut dyn FnMut() -> Option<std::path::PathBuf>,
    ) -> Result<bool, String> {
        (**self).register_font_file(resolve)
    }
}

/// One line of laid-out text (`onTextLayout`), in the content box (y
/// down, points).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextLine {
    /// Its characters.
    pub text: String,
    /// Start offset in the text (UTF-16 units, inclusive).
    pub start: u32,
    /// End offset (UTF-16 units, exclusive).
    pub end: u32,
    /// Left edge.
    pub x: Points,
    /// Top edge.
    pub y: Points,
    /// Typographic width.
    pub width: Points,
    /// Height (ascender + descender + leading).
    pub height: Points,
    /// Above the baseline.
    pub ascender: Points,
    /// Below the baseline.
    pub descender: Points,
    /// Height of capitals.
    pub cap_height: Points,
    /// Height of lowercase letters.
    pub x_height: Points,
}

/// What follows a visual line in [`TextGeometry::lines`].
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TextLineBreak {
    /// The next line continues the text at the same offset.
    Soft,
    /// A mandatory separator, in UTF-16 units (two for CRLF).
    Hard(u32),
    /// The last reported line, without a separator.
    End,
}

impl TextLineBreak {
    /// Whether a character forces a line break (Unicode BK, CR, LF or NL).
    #[doc(hidden)]
    pub const fn is_mandatory(c: char) -> bool {
        matches!(
            c,
            '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}'
        )
    }
}

/// The two logical caret edges of a visual line, in source UTF-16 offsets.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct TextLineBoundary {
    /// The first caret on the line.
    pub start: TextPosition,
    /// The last caret before any separator (equal to `start` on an empty line).
    /// Trailing spaces on a soft wrap are kept here; callers that want to skip
    /// them (such as `RichEditor`) strip them themselves.
    pub end: TextPosition,
    /// How the line ends.
    pub kind: TextLineBreak,
}

/// Which side a caret offset is on where one offset is two places on
/// screen: the end of a wrapped line and the start of the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Affinity {
    /// With the character before the offset: at the end of the earlier
    /// line.
    Upstream,
    /// With the character after the offset: at the start of the later
    /// line.
    #[default]
    Downstream,
}

/// A caret position in a text: a UTF-16 offset and the side it is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub struct TextPosition {
    /// The offset (UTF-16 units).
    pub offset: u32,
    /// Which line it is on where it ends one and starts the next.
    pub affinity: Affinity,
}

impl TextPosition {
    /// The position at `offset` on the side `affinity` says.
    pub const fn new(offset: u32, affinity: Affinity) -> Self {
        Self { offset, affinity }
    }

    /// The index of the line of `lines` (a final layout's, in order) the
    /// caret at this position is on: the line holding the offset, the
    /// earlier of two for [`Affinity::Upstream`] at a line's end; past every
    /// line (the text's end, an empty last line), the last line starting at
    /// or before it. `None` when there are no lines.
    pub fn line(self, lines: &[TextLine]) -> Option<usize> {
        self.line_in(lines.iter().map(|l| l.start..l.end))
    }

    /// [`TextPosition::line`] over the UTF-16 ranges of the lines, for
    /// engines that keep their lines in a type of their own.
    pub fn line_in<I>(self, ranges: I) -> Option<usize>
    where
        I: IntoIterator<Item = Range<u32>>,
        I::IntoIter: Clone,
    {
        let ranges = ranges.into_iter();
        let o = self.offset;
        let holds = |r: &Range<u32>| match self.affinity {
            Affinity::Upstream => r.start < o && o <= r.end,
            Affinity::Downstream => r.start <= o && o < r.end,
        };
        ranges
            .clone()
            .position(|r| holds(&r))
            .or_else(|| {
                let starts = ranges.clone().enumerate();
                starts.filter(|(_, r)| r.start <= o).last().map(|(i, _)| i)
            })
            .or_else(|| ranges.clone().next().map(|_| 0))
    }
}

/// The hit testing of engines that only report their lines: each line's
/// characters spread evenly over its width, left to right.
mod estimate {
    use super::*;

    /// The line a point at height `y` lands on: the one at that height, the
    /// first above the text, the last below it.
    pub(super) fn line_at(lines: &[TextLine], y: Points) -> Option<&TextLine> {
        lines.iter().find(|l| y < l.y + l.height).or(lines.last())
    }

    /// The x of offset `o` (clamped to the line).
    fn x_of(l: &TextLine, o: u32) -> Points {
        let count = l.end.saturating_sub(l.start);
        if count == 0 {
            return l.x;
        }
        let done = o.clamp(l.start, l.end) - l.start;
        l.x + l.width * (done as f32 / count as f32)
    }

    pub(super) fn hit_test(lines: &[TextLine], p: Point<Points>) -> TextPosition {
        let Some(l) = line_at(lines, p.y) else {
            return TextPosition::default();
        };
        let count = l.end.saturating_sub(l.start);
        let fraction = if l.width > Points::ZERO {
            ((p.x - l.x) / l.width).clamp(0.0, 1.0)
        } else {
            0.0
        };
        // At most `count`: the cast cannot truncate.
        let offset = l.start + (fraction * count as f32).round() as u32;
        let affinity = if offset == l.end && count > 0 {
            Affinity::Upstream
        } else {
            Affinity::Downstream
        };
        TextPosition::new(offset, affinity)
    }

    pub(super) fn caret_rect(lines: &[TextLine], position: TextPosition) -> Option<Bounds<Points>> {
        let l = lines.get(position.line(lines)?)?;
        Some(Bounds::new(
            point(x_of(l, position.offset), l.y),
            size(Points::ZERO, l.height),
        ))
    }

    pub(super) fn range_rects(lines: &[TextLine], r: Range<u32>, out: &mut Vec<Bounds<Points>>) {
        if r.start >= r.end {
            return;
        }
        for l in lines.iter().filter(|l| l.start < r.end && r.start < l.end) {
            let x1 = x_of(l, r.start);
            let x2 = if r.end > l.end {
                l.x + l.width
            } else {
                x_of(l, r.end)
            };
            out.push(Bounds::new(point(x1, l.y), size(x2 - x1, l.height)));
        }
    }
}

/// Prepared typesetting state for [`ApproxTextEngine`].
#[doc(hidden)]
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ApproxPrepared {
    /// How many of its characters take room: all but the word joiners.
    wide: usize,
    font: Points,
    line: Points,
    /// How far below its top the baseline of a line is, before inline views
    /// make it taller.
    baseline: Points,
    max_lines: u32,
    /// `textIndent`: how far each paragraph's first line starts in, in
    /// points (0 by default).
    indent: Points,
    /// Its inline views, in text order.
    attachments: Vec<ApproxView>,
    /// Whether one of them reaches past its line, which it makes taller.
    grows: bool,
    astral: Vec<u32>,
    breaks: Vec<usize>,
    /// The indices of its word joiners (the glue of spans' padding,
    /// [`PADDING_GLUE`]), in order: no advance, as on every engine.
    joiners: Vec<u32>,
}

/// An inline view as [`ApproxTextEngine`] stands it in its line.
#[derive(Debug, Clone, Copy)]
struct ApproxView {
    /// The index of its character.
    at: u32,
    width: Points,
    /// How far its top is above the baseline.
    ascent: Points,
    /// How far its bottom is below the baseline.
    descent: Points,
}

impl ApproxPrepared {
    /// Characters this preparation covers.
    #[doc(hidden)]
    pub fn chars(&self) -> usize {
        self.wide + self.joiners.len()
    }
}

impl Default for ApproxPrepared {
    fn default() -> Self {
        let font = px(14.0);
        Self {
            wide: 0,
            font,
            line: font * 1.2,
            baseline: font * 1.2,
            max_lines: 0,
            indent: Points::ZERO,
            attachments: Vec::new(),
            grows: false,
            astral: Vec::new(),
            breaks: Vec::new(),
            joiners: Vec::new(),
        }
    }
}

/// A deterministic, platform-free [`TextEngine`] for headless runs and
/// tests: attachments take their own widths, every other character is `0.55 × font size` wide (in the largest span's
/// font; a word joiner, [`PADDING_GLUE`], none) and lines are as tall as the spans' `lineHeight` (or `1.2 × font size`
/// by default); a text with line breaks measures as wide as its widest line and
/// as tall as its lines (each wrapped on its own), their baseline placed with
/// half-leading around the natural `1.2 × font size` ascent (its descent 0 when
/// unspaced, its x height `0.5 × font size`), where attachments are placed by
/// [`TextAttachment::ascent`] on the line their character wraps to, which is
/// taller where they reach past it (its lines, carets and hits are those of
/// one line, the first). A `textIndent` starts each paragraph's first line
/// that far in and narrows it by as much.
#[derive(Debug, Default, Clone, Copy)]
pub struct ApproxTextEngine;

impl TextEngine for ApproxTextEngine {
    type Prepared = ApproxPrepared;

    fn prepare(&self, text: &AttributedText) -> Self::Prepared {
        self.prepare_aligned(text, &AttachmentAlignments::default())
    }

    fn prepare_aligned(
        &self,
        text: &AttributedText,
        alignments: &AttachmentAlignments,
    ) -> Self::Prepared {
        let (font, line) = text.approx_metrics();
        let mut chars = 0;
        // Both empty (no allocation) in most texts: the characters of two
        // UTF-16 units, and the word joiners.
        let (mut astral, mut joiners) = (Vec::new(), Vec::new());
        // The first attachment not passed yet. An index: an iterator here
        // costs every character of three bytes an instruction.
        let mut next = 0;
        for c in text.text.chars() {
            if c.len_utf16() == 2 {
                astral.extend(u32::try_from(chars).ok());
            } else if c == PADDING_GLUE {
                // One an attachment stands on is as wide as that.
                let unit = chars + astral.len();
                let at = |i: usize| text.attachments.get(i).map(|a| a.index as usize);
                while at(next).is_some_and(|at| at < unit) {
                    next += 1;
                }
                if at(next) != Some(unit) {
                    joiners.extend(u32::try_from(chars).ok());
                }
            }
            chars += 1;
        }
        // Empty (no allocation) for a text of one line. Word joiners take
        // no room.
        let breaks = match text.text.contains('\n') {
            true => {
                let (mut start, mut passed) = (0, 0);
                text.text
                    .split('\n')
                    .map(|l| {
                        let end = start + l.chars().count();
                        let to = joiners.partition_point(|&j| (j as usize) < end);
                        let wide = end - start - (to - passed);
                        (start, passed) = (end + 1, to);
                        wide
                    })
                    .collect()
            }
            false => Vec::new(),
        };
        let metrics = FontExtent::new(font * 1.2, Points::ZERO, font * 0.5);
        let strut_font = match text.paragraph_strut {
            Some(strut) if strut.line_height.0 > 0.0 => strut.font_size,
            // A directly constructed text has no root strut: keep the
            // historic estimate based on its largest span font.
            _ => font,
        };
        // The natural ascent plus half-leading.
        let natural = strut_font * 1.2;
        let baseline = natural + (line - natural) * 0.5;
        // Attachment indices count UTF-16 units. Count each surrogate pair
        // before a placeholder only once, as the line measurements do.
        let mut pairs = 0;
        let attachments: Vec<_> = text
            .attachments
            .iter()
            .map(|a| {
                while astral
                    .get(pairs)
                    .is_some_and(|&at| at as usize + pairs < a.index as usize)
                {
                    pairs += 1;
                }
                let ascent = alignments.ascent(a, metrics);
                ApproxView {
                    at: a.index.saturating_sub(pairs as u32),
                    width: a.width,
                    ascent,
                    descent: a.height - ascent,
                }
            })
            .collect();
        let mut prepared = ApproxPrepared {
            wide: chars - joiners.len(),
            font,
            line,
            baseline,
            max_lines: text.max_lines,
            indent: Points::ZERO,
            grows: false,
            attachments,
            astral,
            breaks,
            joiners,
        };
        prepared.grows = prepared
            .attachments
            .iter()
            .any(|a| prepared.past(a) != (Points::ZERO, Points::ZERO));
        prepared
    }

    fn prepare_with(
        &self,
        text: &AttributedText,
        alignments: &AttachmentAlignments,
        options: &TextOptions,
    ) -> Self::Prepared {
        let mut prepared = self.prepare_aligned(text, alignments);
        // `TextOptions` keeps an indent that is not positive out.
        prepared.indent = options.indent.unwrap_or(Points::ZERO);
        prepared
    }

    /// The first line's baseline from the top of the box, below what inline
    /// views reach past its top.
    #[inline]
    fn first_baseline(&self, prepared: &Self::Prepared, width: Points) -> Option<Points> {
        Some(match prepared.grows {
            true => prepared.grown_baseline(width),
            false => prepared.baseline,
        })
    }

    fn measure(&self, prepared: &Self::Prepared, max_width: Option<Points>) -> Size<Points> {
        if prepared.grows {
            return prepared.grown::<false>(max_width).size;
        }
        prepared.flow(max_width, |_, _, _| {})
    }

    fn layout(&self, prepared: &Self::Prepared, size: Size<Points>) -> TextLayout {
        // Each character as wide as the others, reported as one line.
        let line = prepared.line;
        let font = prepared.font;
        let baseline = prepared.baseline;
        let advance = font * 0.55;
        let chars = prepared.wide + prepared.joiners.len();
        let units = chars.saturating_add(prepared.astral.len());
        let mut layout = ApproxLayout {
            attachments: Vec::new(),
            attachment_widths: Vec::new(),
            line: TextLine {
                end: u32::try_from(units).unwrap_or(u32::MAX),
                width: size.width,
                height: line,
                ascender: baseline,
                descender: (line - baseline).max(Points::ZERO),
                x_height: font * 0.5,
                ..TextLine::default()
            },
            advance,
            chars: u32::try_from(chars).unwrap_or(u32::MAX),
            astral: prepared.astral.clone(),
        };
        layout.attachment_widths = prepared
            .attachments
            .iter()
            .map(|a| (a.at, a.width))
            .chain(prepared.joiners.iter().map(|&k| (k, Points::ZERO)))
            .collect();
        layout.attachment_widths.sort_unstable_by_key(|&(k, _)| k);
        if prepared.grows {
            let grown = prepared.grown::<true>(Some(size.width));
            let (above, below) = grown.first;
            layout.attachments = grown.views;
            layout.line.height += above + below;
            layout.line.ascender += above;
            layout.line.descender += below;
        } else if !prepared.attachments.is_empty() {
            layout.attachments.reserve(prepared.attachments.len());
            prepared.flow(Some(size.width), |a, row, x| {
                let at = point(x, line * row + (baseline - a.ascent));
                layout.attachments.push(prepared.shows(row).then_some(at));
            });
        }
        TextLayout(Arc::new(layout))
    }

    fn lines(&self, layout: &TextLayout) -> Vec<TextLine> {
        layout
            .downcast::<ApproxLayout>()
            .map_or_else(Vec::new, |l| vec![l.line.clone()])
    }

    fn attachments(&self, layout: &TextLayout) -> Vec<Option<Point<Points>>> {
        layout
            .downcast::<ApproxLayout>()
            .map_or_else(Vec::new, |l| l.attachments.clone())
    }

    fn hit_test(&self, layout: &TextLayout, p: Point<Points>) -> TextPosition {
        let Some(l) = layout.downcast::<ApproxLayout>() else {
            return TextPosition::default();
        };
        TextPosition::new(l.unit_of(l.hit_x(p.x)), Affinity::Downstream)
    }

    fn caret_rect(&self, layout: &TextLayout, position: TextPosition) -> Option<Bounds<Points>> {
        let l = layout.downcast::<ApproxLayout>()?;
        Some(Bounds::new(
            point(l.x_of(position.offset), l.line.y),
            size(Points::ZERO, l.line.height),
        ))
    }

    fn range_rects(&self, layout: &TextLayout, range: Range<u32>, out: &mut Vec<Bounds<Points>>) {
        let Some(l) = layout.downcast::<ApproxLayout>() else {
            return;
        };
        if range.start >= range.end || range.start >= l.line.end {
            return;
        }
        let (x1, x2) = (l.x_of(range.start), l.x_of(range.end));
        out.push(Bounds::new(
            point(x1, l.line.y),
            size(x2 - x1, l.line.height),
        ));
    }

    fn register_font(&self, _: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

/// The lines of a text whose inline views make some of them taller
/// ([`ApproxPrepared::grown`]).
#[derive(Default)]
struct ApproxGrown {
    size: Size<Points>,
    /// Where each view is, for a layout; `None` on a line past the limit.
    views: Vec<Option<Point<Points>>>,
    /// How far views reach past the first line's top and bottom.
    first: (Points, Points),
    /// How much taller the lines before the one being filled are.
    taller: Points,
    /// The one being filled, the first of its views, and how far these reach
    /// past it.
    row: f32,
    start: usize,
    past: (Points, Points),
}

impl ApproxGrown {
    /// Goes on to line `row`: the views of the one before are known, and go
    /// down with its baseline.
    fn next_line(&mut self, row: f32) {
        let past = std::mem::take(&mut self.past);
        for view in self.views[self.start..].iter_mut().flatten() {
            view.y += past.0;
        }
        if self.row == 0. {
            self.first = past;
        }
        self.taller += past.0 + past.1;
        self.row = row;
        self.start = self.views.len();
    }
}

impl ApproxPrepared {
    /// Whether line `row` is within the limit of lines.
    fn shows(&self, row: f32) -> bool {
        self.max_lines == 0 || row < self.max_lines as f32
    }

    /// How far a view reaches past the top and the bottom of its line, at
    /// least 0. The font has no descent, so the baseline of a tight line is
    /// below its bottom, and so is what stands on it: that is not past it.
    fn past(&self, a: &ApproxView) -> (Points, Points) {
        let below = (self.line - self.baseline).max(Points::ZERO);
        (
            (a.ascent - self.baseline).max(Points::ZERO),
            (a.descent - below).max(Points::ZERO),
        )
    }

    /// The first line's baseline, below what views reach past its top. Out of
    /// line, so that reading that of any other text saves no registers for it.
    #[cold]
    fn grown_baseline(&self, width: Points) -> Points {
        let mut above = Points::ZERO;
        self.flow(Some(width), |a, row, _| {
            if row == 0. {
                above = above.max(self.past(a).0);
            }
        });
        self.baseline + above
    }

    /// Its lines, each as much taller as the views on it reach past it, and
    /// with `PLACE` where these are.
    fn grown<const PLACE: bool>(&self, width: Option<Points>) -> ApproxGrown {
        let mut grown = ApproxGrown::default();
        if PLACE {
            grown.views.reserve(self.attachments.len());
        }
        let size = self.flow(width, |a, row, x| {
            let shown = self.shows(row);
            if shown {
                if row != grown.row {
                    grown.next_line(row);
                }
                let ((above, below), past) = (grown.past, self.past(a));
                grown.past = (above.max(past.0), below.max(past.1));
            }
            if PLACE {
                let top = self.baseline - a.ascent;
                let at = point(x, self.line * row + grown.taller + top);
                grown.views.push(shown.then_some(at));
            }
        });
        grown.next_line(f32::INFINITY);
        grown.size = Size {
            height: size.height + grown.taller,
            ..size
        };
        grown
    }

    // Measure and place with the same advances. A run of text flows across
    // the available width; an inline view wraps as one box.
    fn flow(
        &self,
        width: Option<Points>,
        mut place: impl FnMut(&ApproxView, f32, Points),
    ) -> Size<Points> {
        let limit = width
            .filter(|w| *w > Points::ZERO)
            .unwrap_or(Points(f32::INFINITY));
        let paragraphs = if self.breaks.is_empty() {
            std::slice::from_ref(&self.wide)
        } else {
            &self.breaks
        };
        let mut views = self.attachments.iter().map(|a| {
            let joiners = self.joiners.partition_point(|&j| j < a.at);
            (a.at as usize - joiners, a)
        });
        let mut view = views.next();
        let mut widest = Points::ZERO;
        let mut row = 0.;
        let mut start = 0;
        for &chars in paragraphs {
            let end = start + chars;
            let mut x = self.indent;
            loop {
                let next = view.filter(|&(k, _)| k < end);
                let k = next.map_or(end, |(k, _)| k);
                x += Points(k.saturating_sub(start) as f32 * self.font.0 * 0.55);
                if x > limit {
                    let wraps = (x / limit).ceil() - 1.;
                    row += wraps;
                    x -= limit * wraps;
                    widest = limit;
                }
                let Some((_, a)) = next else { break };
                if x > Points::ZERO && x + a.width > limit {
                    widest = limit;
                    row += 1.;
                    x = Points::ZERO;
                }
                place(a, row, x);
                x += a.width.min(limit);
                start = k + 1;
                view = views.next();
            }
            widest = widest.max(x);
            row += 1.;
            start = end + 1;
        }
        if self.max_lines > 0 {
            row = row.min(self.max_lines as f32);
        }
        size(widest, self.line * row)
    }
}

/// [`ApproxTextEngine`]'s final layout: reported as one line.
struct ApproxLayout {
    attachments: Vec<Option<Point<Points>>>,
    /// `(char_index, width)` of each attachment, sorted by `char_index`.
    attachment_widths: Vec<(u32, Points)>,
    line: TextLine,
    /// The width of every character.
    advance: Points,
    chars: u32,
    /// The indices of the characters two UTF-16 units long, in order.
    astral: Vec<u32>,
}

impl ApproxLayout {
    /// The UTF-16 offset of character `k`.
    fn unit_of(&self, k: u32) -> u32 {
        let before = self.astral.partition_point(|&i| i < k);
        k.saturating_add(u32::try_from(before).unwrap_or(u32::MAX))
    }

    /// The character at UTF-16 offset `o`: the one it starts, or the one
    /// it is inside (between the two units of a surrogate pair).
    fn char_at(&self, o: u32) -> u32 {
        let mut k = o;
        for (j, &i) in self.astral.iter().enumerate() {
            let start = i.saturating_add(u32::try_from(j).unwrap_or(u32::MAX));
            if start >= o {
                break;
            }
            k = if start.saturating_add(1) == o {
                i
            } else {
                k.saturating_sub(1)
            };
        }
        k.min(self.chars)
    }

    /// The x of the caret at UTF-16 offset `o`.
    fn x_of(&self, o: u32) -> Points {
        let k = self.char_at(o);
        let mut x = self.advance * k as f32;
        for &(at, width) in &self.attachment_widths {
            if at >= k {
                break;
            }
            x += width - self.advance;
        }
        x
    }

    /// The character boundary nearest horizontal position `x`.
    fn hit_x(&self, x: Points) -> u32 {
        if x <= Points::ZERO {
            return 0;
        }
        if self.attachment_widths.is_empty() {
            return if self.advance > Points::ZERO {
                // Clamped to `0..=chars` first: the cast cannot truncate.
                (x / self.advance).round().clamp(0.0, self.chars as f32) as u32
            } else {
                0
            };
        }
        let mut seg_start = 0u32;
        let mut cur_x = Points::ZERO;
        for &(at, width) in &self.attachment_widths {
            let at = at.min(self.chars);
            if at > seg_start {
                let n = at - seg_start;
                let run_end = cur_x + self.advance * n as f32;
                if x < run_end {
                    let step = if self.advance > Points::ZERO {
                        ((x - cur_x) / self.advance).round().clamp(0.0, n as f32) as u32
                    } else {
                        0
                    };
                    return seg_start + step;
                }
                cur_x = run_end;
            }
            let att_end = cur_x + width;
            if x < att_end {
                return if x < cur_x + width * 0.5 {
                    at
                } else {
                    (at + 1).min(self.chars)
                };
            }
            cur_x = att_end;
            seg_start = (at + 1).min(self.chars);
        }
        if seg_start < self.chars {
            let n = self.chars - seg_start;
            let step = if self.advance > Points::ZERO {
                ((x - cur_x) / self.advance).round().clamp(0.0, n as f32) as u32
            } else {
                0
            };
            return seg_start + step;
        }
        self.chars
    }
}

/// Content-addressed text measurements shared by all nodes of a surface,
/// so identical texts (list rows, recycled cells) are measured once.
///
/// Approximate LRU with two generations: lookups hit the current one or
/// promote from the previous one; when the current generation is full it
/// becomes the previous one. O(1), and never more than `2 * GENERATION`
/// entries.
///
/// It also holds the surface's pixel ratio: measurements are rounded up to
/// its device pixels ([`MeasureCache::pixel_ratio`]), so they are only
/// valid for one ratio and go when it changes. On a grid surface (a
/// terminal) they are rounded up to its whole Cells instead
/// ([`MeasureCache::set_cell`]).
pub(crate) struct MeasureCache<P> {
    current: FxHashMap<(u64, u32), Size<Points>>,
    previous: FxHashMap<(u64, u32), Size<Points>>,
    /// Final layouts of plain text by content, in two generations like the
    /// sizes: a text equal to the one laid out (colors aside), in a box of
    /// the same size, shows the same layout ([`MeasureCache::laid_out`]).
    laid: FxHashMap<(u64, u32, u32), SharedLayout>,
    laid_previous: FxHashMap<(u64, u32, u32), SharedLayout>,
    /// Total UTF-8 text bytes held in [`Self::laid`], capping retained native
    /// layout memory when long multi-script paragraphs animate.
    laid_bytes: usize,
    pixel_ratio: f32,
    cell: Option<Size<Points>>,
    /// The commit of a burst of resizes under way (`Core::set_resizing`):
    /// text it did not find near the screen is not measured.
    pub(crate) resizing: Option<u32>,
    /// The height and optional first-line baseline of each style (with the
    /// paragraph's strut) a text far from the screen was estimated in, measured
    /// on one character ([`MeasureCache::line`], [`MeasureCache::line_baseline`]):
    /// a few styles make most texts.
    lines: Vec<LineMetrics>,
    /// Monotonic commit counter bumped at the start of `Core::commit_items`:
    /// deferred estimates created in the current commit never set
    /// `resize_settling` when realized in a later round of the same commit.
    pub(crate) commit_seq: u64,
    /// How many times the text engine measured a text, which no clearing
    /// resets ([`crate::WorkCounts::text_measures`]).
    pub(crate) measures: u64,
    /// How many text measurements the node or this cache held
    /// ([`crate::WorkCounts::text_cache_hits`]).
    pub(crate) hits: u64,
    /// How many texts were prepared for typesetting where this cache was at
    /// hand ([`crate::WorkCounts::text_prepares`]).
    pub(crate) prepares: u64,
    /// How many texts took a final layout from [`MeasureCache::laid_out`]
    /// ([`crate::WorkCounts::text_layout_shared`]).
    pub(crate) laid_shared: u64,
    /// Whether the text engine's work is timed (`Core::set_phase_timing`).
    pub(crate) timing: bool,
    /// The text engine's time since the last commit phase took it, while
    /// [`MeasureCache::timing`] (`core/phases.rs`).
    pub(crate) typeset: std::time::Duration,
    /// Layout nodes whose `TextContext::prepared` was populated during this
    /// commit and should be released once `flush_text` finishes laying out
    /// (unless a live resize is under way).
    pub(crate) prepared_layouts: Vec<taffy::NodeId>,
    /// Layout nodes of texts that keep `TextContext::prepared` past their
    /// commit, laid out at another width in a burst of width changes, until
    /// it ends (`Core::release_kept_text`).
    pub(crate) kept: Vec<taffy::NodeId>,
    /// A commit kept a text's typesetting state since the driver last
    /// asked (`Core::take_text_kept`).
    pub(crate) kept_by_commit: bool,
    /// Typesetting states equal texts share ([`SharedPrepared`]).
    pub(crate) shared: SharedPrepared<P>,
}

/// Cached one-character line height and lazily computed first-line baseline
/// for deferred text estimation (`core/text_measure.rs`).
struct LineMetrics {
    style: ResolvedTextStyle,
    strut: Option<ResolvedTextStyle>,
    height: Points,
    baseline: Option<Option<Points>>,
}

/// The typesetting state ([`TextEngine::Prepared`]) of the texts a
/// surface prepared in this commit, shared by every block whose text is
/// the same: the rows of a list that say the same thing, the field sample
/// of each input. Each block holds a reference while it is laid out, as it
/// held its own state before.
///
/// Released once the commit is laid out (`Core::commit_items`), its
/// rounds done, or once a live resize ends: holding no state between
/// commits is what keeps a long page's typesetting from staying in
/// memory. Within a commit a later round (the rows a list binds once it
/// placed the first ones) takes the states an earlier one prepared.
///
/// Keyed by the block's layout hash (its text's
/// [`AttributedText::layout_hash`] with what else preparing reads:
/// alignments, options), and checked against the text it was prepared
/// from: the same text, or one differing in colors alone when the engine
/// draws them from the text ([`TextEngine::draws_colors_from_text`]).
/// Two generations, as [`MeasureCache`]'s measurements: never more than
/// `2 * GENERATION` states.
pub(crate) struct SharedPrepared<P> {
    current: FxHashMap<u64, SharedEntry<P>>,
    previous: FxHashMap<u64, SharedEntry<P>>,
    /// How many times a block took a state another block prepared.
    pub(crate) hits: u64,
}

/// A final layout kept by [`MeasureCache::laid_out`], with the text and
/// options it was laid out for.
struct SharedLayout {
    text: Arc<AttributedText>,
    options: TextOptions,
    layout: TextLayout,
}

struct SharedEntry<P> {
    text: Arc<AttributedText>,
    alignments: AttachmentAlignments,
    options: TextOptions,
    prepared: std::rc::Rc<P>,
}

impl<P> Default for SharedPrepared<P> {
    fn default() -> Self {
        Self {
            current: FxHashMap::default(),
            previous: FxHashMap::default(),
            hits: 0,
        }
    }
}

impl<P> SharedPrepared<P> {
    const GENERATION: usize = 128;

    /// The state kept under `key` when it was prepared from a text that
    /// typesets as `text` does.
    pub(crate) fn get(
        &mut self,
        key: u64,
        text: &Arc<AttributedText>,
        alignments: &AttachmentAlignments,
        options: &TextOptions,
        colors_from_text: bool,
    ) -> Option<std::rc::Rc<P>> {
        let fits = |e: &SharedEntry<P>| {
            e.alignments == *alignments
                && e.options == *options
                && (Arc::ptr_eq(&e.text, text)
                    || if colors_from_text {
                        e.text.same_but_colors(text)
                    } else {
                        *e.text == **text
                    })
        };
        if let Some(e) = self.current.get(&key) {
            if !fits(e) {
                return None;
            }
            self.hits += 1;
            return Some(e.prepared.clone());
        }
        let e = self.previous.remove(&key)?;
        if !fits(&e) {
            return None;
        }
        self.hits += 1;
        let prepared = e.prepared.clone();
        self.insert_entry(key, e);
        Some(prepared)
    }

    /// Keeps `prepared`, `text`'s state, for the next block with that
    /// text in this commit.
    pub(crate) fn insert(
        &mut self,
        key: u64,
        text: &Arc<AttributedText>,
        alignments: &AttachmentAlignments,
        options: &TextOptions,
        prepared: &std::rc::Rc<P>,
    ) {
        self.insert_entry(
            key,
            SharedEntry {
                text: text.clone(),
                alignments: alignments.clone(),
                options: *options,
                prepared: prepared.clone(),
            },
        );
    }

    fn insert_entry(&mut self, key: u64, entry: SharedEntry<P>) {
        if self.current.len() >= Self::GENERATION && !self.current.contains_key(&key) {
            self.previous = std::mem::take(&mut self.current);
            self.current.reserve(Self::GENERATION);
        }
        self.current.insert(key, entry);
    }

    /// Lets every state go (the commit is laid out, the fonts changed).
    pub(crate) fn clear(&mut self) {
        self.current.clear();
        self.previous.clear();
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.current.len() + self.previous.len()
    }
}

impl<P> Default for MeasureCache<P> {
    fn default() -> Self {
        Self {
            current: FxHashMap::default(),
            previous: FxHashMap::default(),
            laid: FxHashMap::default(),
            laid_previous: FxHashMap::default(),
            laid_bytes: 0,
            pixel_ratio: 1.0,
            cell: None,
            resizing: None,
            lines: Vec::new(),
            commit_seq: 0,
            measures: 0,
            hits: 0,
            prepares: 0,
            laid_shared: 0,
            timing: false,
            typeset: std::time::Duration::ZERO,
            prepared_layouts: Vec::new(),
            kept: Vec::new(),
            kept_by_commit: false,
            shared: SharedPrepared::default(),
        }
    }
}

impl<P> MeasureCache<P> {
    /// The most sizes per generation. A page holds about as many texts as
    /// one generation: a table of 150 rows by 6 columns (900 texts) swapped
    /// out and back in finds all of them, where 512 measured most of them
    /// again. A size is a few bytes.
    const GENERATION: usize = 2048;
    /// The most line heights [`MeasureCache::learn_line`] keeps; a text in
    /// another style is estimated as before.
    const LINES: usize = 32;
    /// The most final layouts per generation ([`MeasureCache::laid_out`]):
    /// both generations hold as many as the sizes' ones, so a page shown
    /// again (a tab switched back) takes its texts' layouts instead of
    /// typesetting each again. Only texts that left the screen cost memory
    /// here: the shown ones hold their layouts anyway.
    const LAYOUTS: usize = 2048;
    /// UTF-8 text byte budget per generation of [`Self::laid`]: holds ~2,000
    /// short labels while capping retained native `CTLine`/`CTRun` memory for
    /// long multi-script paragraphs during continuous font-size or width sweeps.
    const LAYOUT_BYTES: usize = 80_000;
    /// Retained capacity ceiling for [`Self::prepared_layouts`] between
    /// commits so a large initial mount does not keep a large scratch buffer.
    pub(crate) const PREPARED_SCRATCH_CAP: usize = 256;

    /// Records a layout node whose `TextContext::prepared` was created during
    /// this commit, so `Core::flush_text` can release it once layout finishes.
    #[inline]
    pub(crate) fn record_prepared(&mut self, layout: taffy::NodeId) {
        if self.resizing.is_none() {
            self.prepared_layouts.push(layout);
        }
    }

    /// Clears [`Self::prepared_layouts`] and trims oversized scratch
    /// capacity, and lets the shared states go ([`SharedPrepared`]).
    pub(crate) fn clear_prepared(&mut self) {
        self.shared.clear();
        self.prepared_layouts.clear();
        if self.prepared_layouts.capacity() > Self::PREPARED_SCRATCH_CAP {
            self.prepared_layouts.shrink_to(Self::PREPARED_SCRATCH_CAP);
        }
    }

    /// The device pixels per point the measurements are rounded to.
    pub(crate) fn pixel_ratio(&self) -> f32 {
        self.pixel_ratio
    }

    /// Measures for `ratio` from now on; returns whether it changed (the
    /// measurements cached for the previous ratio are dropped).
    pub(crate) fn set_pixel_ratio(&mut self, ratio: f32) -> bool {
        let ratio = if ratio.is_finite() && ratio > 0.0 {
            ratio
        } else {
            1.0
        };
        if ratio == self.pixel_ratio {
            return false;
        }
        self.pixel_ratio = ratio;
        self.clear();
        true
    }

    /// Measures on a grid of `cell` (a terminal's Cells) from now on, or to
    /// device pixels with `None`; returns whether it changed (the
    /// measurements cached before are dropped).
    pub(crate) fn set_cell(&mut self, cell: Option<Size<Points>>) -> bool {
        if cell == self.cell {
            return false;
        }
        self.cell = cell;
        self.clear();
        true
    }

    /// `size` rounded up to whole Cells on a grid surface: a text is never
    /// shorter or narrower than the Cells it takes, so the frames rounded
    /// to Cells never cut its last line or glyph. `None` off a grid.
    pub(crate) fn on_cells(&self, size: Size<Points>) -> Option<Size<Points>> {
        let cell = self.cell?;
        let up = |v: Points, c: Points| Points(((v.0 / c.0) - 1.0e-3).ceil().max(0.0) * c.0);
        Some(Size::new(
            up(size.width, cell.width),
            up(size.height, cell.height),
        ))
    }

    /// Whether it measures on a grid surface (a terminal's Cells).
    pub(crate) fn on_grid(&self) -> bool {
        self.cell.is_some()
    }

    /// Drops every measurement (the fonts changed), keeping the ratio.
    pub(crate) fn clear(&mut self) {
        self.current.clear();
        self.previous.clear();
        self.laid.clear();
        self.laid_previous.clear();
        self.laid_bytes = 0;
        self.lines.clear();
        // Typesetting states hold the fonts they were made with.
        self.shared.clear();
    }

    /// The height of a line of text in `style` under `strut`, as measured
    /// and kept by [`MeasureCache::learn_line`].
    pub(crate) fn line(
        &self,
        style: &ResolvedTextStyle,
        strut: &Option<ResolvedTextStyle>,
    ) -> Option<Points> {
        self.lines
            .iter()
            .find(|entry| entry.style == *style && entry.strut == *strut)
            .map(|entry| entry.height)
    }

    /// Keeps the height of a line of text in `style` under `strut`, up to
    /// [`MeasureCache::LINES`] styles.
    pub(crate) fn learn_line(
        &mut self,
        style: ResolvedTextStyle,
        strut: Option<ResolvedTextStyle>,
        line: Points,
    ) {
        if let Some(entry) = self
            .lines
            .iter_mut()
            .find(|entry| entry.style == style && entry.strut == strut)
        {
            entry.height = line;
            return;
        }
        if self.lines.len() < Self::LINES {
            self.lines.push(LineMetrics {
                style,
                strut,
                height: line,
                baseline: None,
            });
        }
    }

    /// Whether `(style, strut)` is already in [`Self::lines`] or there is room
    /// to store it, so deferred baseline estimation never prepares a sample
    /// that cannot be cached.
    pub(crate) fn can_cache_line(
        &self,
        style: &ResolvedTextStyle,
        strut: &Option<ResolvedTextStyle>,
    ) -> bool {
        self.lines.len() < Self::LINES
            || self
                .lines
                .iter()
                .any(|entry| entry.style == *style && entry.strut == *strut)
    }

    /// The first-line baseline of text in `style` under `strut`, when already
    /// measured and kept by [`MeasureCache::learn_line_baseline`].
    pub(crate) fn line_baseline(
        &self,
        style: &ResolvedTextStyle,
        strut: &Option<ResolvedTextStyle>,
    ) -> Option<Option<Points>> {
        self.lines
            .iter()
            .find(|entry| entry.style == *style && entry.strut == *strut)
            .and_then(|entry| entry.baseline)
    }

    /// Keeps the height and first-line baseline of text in `style` under
    /// `strut`, up to [`MeasureCache::LINES`] styles.
    pub(crate) fn learn_line_baseline(
        &mut self,
        style: ResolvedTextStyle,
        strut: Option<ResolvedTextStyle>,
        line: Points,
        baseline: Option<Points>,
    ) {
        if let Some(entry) = self
            .lines
            .iter_mut()
            .find(|entry| entry.style == style && entry.strut == strut)
        {
            entry.height = line;
            entry.baseline = Some(baseline);
            return;
        }
        if self.lines.len() < Self::LINES {
            self.lines.push(LineMetrics {
                style,
                strut,
                height: line,
                baseline: Some(baseline),
            });
        }
    }

    #[inline]
    fn key(layout_hash: u64, max_width: Option<Points>) -> (u64, u32) {
        // NaN never comes from taffy, so it can stand for "unconstrained".
        (layout_hash, max_width.map_or(f32::NAN, |w| w.0).to_bits())
    }

    pub(crate) fn get(
        &mut self,
        layout_hash: u64,
        max_width: Option<Points>,
    ) -> Option<Size<Points>> {
        let key = Self::key(layout_hash, max_width);
        if let Some(&size) = self.current.get(&key) {
            return Some(size);
        }
        let size = self.previous.remove(&key)?;
        self.insert_key(key, size);
        Some(size)
    }

    pub(crate) fn insert(
        &mut self,
        layout_hash: u64,
        max_width: Option<Points>,
        size: Size<Points>,
    ) {
        self.insert_key(Self::key(layout_hash, max_width), size);
    }

    fn insert_key(&mut self, key: (u64, u32), size: Size<Points>) {
        // Taking the place of an entry of this generation fills nothing.
        if self.current.len() >= Self::GENERATION && !self.current.contains_key(&key) {
            self.previous = std::mem::take(&mut self.current);
            self.current.reserve(Self::GENERATION);
        }
        self.current.insert(key, size);
    }

    /// The final layout kept for a text with `layout_hash` in a box of
    /// `size`, when one is cached for a text that typesets and draws as
    /// `text` does with `options`: colors aside, as [`SharedPrepared`]
    /// matches texts, since the hash alone may collide and the platform keeps
    /// what it draws other than colors (decorations) in the layout.
    pub(crate) fn laid_out(
        &mut self,
        layout_hash: u64,
        size: Size<Points>,
        text: &Arc<AttributedText>,
        options: &TextOptions,
    ) -> Option<TextLayout> {
        let key = Self::laid_key(layout_hash, size);
        let fits = |e: &SharedLayout| {
            e.options == *options && (Arc::ptr_eq(&e.text, text) || e.text.same_but_colors(text))
        };
        if let Some(e) = self.laid.get(&key) {
            if !fits(e) {
                return None;
            }
            return Some(e.layout.clone());
        }
        let e = self.laid_previous.remove(&key)?;
        if !fits(&e) {
            return None;
        }
        let layout = e.layout.clone();
        self.insert_laid_key(key, e);
        Some(layout)
    }

    /// Keeps `layout`, the final layout of `text` with `options` (its
    /// hash `layout_hash`) in a box of `size` ([`MeasureCache::laid_out`]).
    pub(crate) fn insert_laid(
        &mut self,
        layout_hash: u64,
        size: Size<Points>,
        text: &Arc<AttributedText>,
        options: &TextOptions,
        layout: TextLayout,
    ) {
        self.insert_laid_key(
            Self::laid_key(layout_hash, size),
            SharedLayout {
                text: text.clone(),
                options: *options,
                layout,
            },
        );
    }

    fn laid_key(layout_hash: u64, size: Size<Points>) -> (u64, u32, u32) {
        (layout_hash, size.width.0.to_bits(), size.height.0.to_bits())
    }

    fn insert_laid_key(&mut self, key: (u64, u32, u32), entry: SharedLayout) {
        let weight = entry.text.text.len();
        // Taking the place of an entry of this generation fills nothing.
        if !self.laid.contains_key(&key)
            && (self.laid.len() >= Self::LAYOUTS
                || (self.laid_bytes >= Self::LAYOUT_BYTES && !self.laid.is_empty()))
        {
            self.laid_previous = std::mem::take(&mut self.laid);
            self.laid_bytes = 0;
        }
        if let Some(prev) = self.laid.insert(key, entry) {
            self.laid_bytes = self.laid_bytes.saturating_sub(prev.text.text.len());
        }
        self.laid_bytes = self.laid_bytes.saturating_add(weight);
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.current.len() + self.previous.len()
    }
}

/// The TrueType or OpenType data of a font file, which the text engines
/// register: `data` itself, or what a WOFF or WOFF2 file holds,
/// decompressed (WOFF2's transformed glyph tables rebuilt).
pub fn font_data(data: &[u8]) -> Result<std::borrow::Cow<'_, [u8]>, String> {
    if data.is_empty() {
        return Err("font is empty (0 bytes)".to_owned());
    }
    if !woff::is_woff(data) {
        return Ok(std::borrow::Cow::Borrowed(data));
    }
    // A web runtime has the decoder once its gate ran ([`woff`]).
    let decode = woff::decoder().ok_or("this web runtime's WOFF decoder did not load")?;
    decode(data).map(std::borrow::Cow::Owned)
}

/// Keeps a font file a host registers, once: `false` when `fonts` holds the
/// same bytes already, so registering a file again changes nothing.
pub fn keep_font(fonts: &mut Vec<Vec<u8>>, data: &[u8]) -> bool {
    if fonts.iter().any(|font| font == data) {
        return false;
    }
    fonts.push(data.to_vec());
    true
}

/// The family name a font registers under, which `fontFamily` names: its
/// typographic family (name 16) when it has one, else its family (name
/// 1). A WOFF or WOFF2 font's is the one of the font it holds.
pub fn font_family(data: &[u8]) -> Result<String, String> {
    let data = font_data(data)?;
    let font = parse_font(&data).map_err(|e| format!("not a font: {e}"))?;
    font_name(&font, skrifa::raw::types::NameId::TYPOGRAPHIC_FAMILY_NAME)
        .or_else(|| font_name(&font, skrifa::raw::types::NameId::FAMILY_NAME))
        .ok_or_else(|| "the font has no family name".to_owned())
}

/// `data`'s first font, if it has the tables every font does.
fn parse_font(data: &[u8]) -> Result<skrifa::FontRef<'_>, String> {
    use skrifa::raw::TableProvider as _;
    let font = skrifa::FontRef::from_index(data, 0).map_err(|e| e.to_string())?;
    font.head().map_err(|e| e.to_string())?;
    Ok(font)
}

/// A font's first name `id` in a Unicode encoding (the Unicode platform, or
/// Windows' symbol or BMP encoding), the ones a family name is read from.
fn font_name(font: &skrifa::FontRef<'_>, id: skrifa::raw::types::NameId) -> Option<String> {
    use skrifa::raw::TableProvider as _;
    let name = font.name().ok()?;
    name.name_record()
        .iter()
        .filter(|r| {
            r.name_id() == id && matches!((r.platform_id(), r.encoding_id()), (0, _) | (3, 0 | 1))
        })
        .find_map(|r| r.string(name.string_data()).ok())
        .map(|s| s.chars().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No character that turns the text slips past the scan, wherever it
    /// stands among the 16 bytes, and ordinary text stays on the fast path.
    #[test]
    fn the_one_way_scan_finds_every_character_that_turns_the_text() {
        for c in (1..=u32::from(char::MAX)).filter_map(char::from_u32) {
            let turns = crate::core::is_right_to_left(c)
                || matches!(c, '\u{200E}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
            if turns {
                for at in [0, 1, 13, 14, 15, 16, 17, 18] {
                    let text = format!("{}{c}{}", "a".repeat(at), "b".repeat(at % 3));
                    assert!(!runs_one_way(&text, 2), "{text:?}");
                }
            }
        }
        for text in [
            "",
            "a\u{fffc}\u{2060}→\u{2060}\u{fffc}b “c” — d… ≤ 1,234\n",
            "слово 類型 カー 한글 ไทย हिन्दी 😀",
        ] {
            assert!(runs_one_way(text, 2), "{text:?}");
        }
        assert!(!runs_one_way(&"a".repeat(129), 2));
    }

    /// The tables against `unicode_linebreak` itself, with every two classes
    /// before the pair.
    #[test]
    fn padding_break_tables_match_the_algorithm() {
        use unicode_linebreak::{BreakClass::*, break_property, linebreaks};
        let breaks = |s: &str, at: usize| linebreaks(s).any(|(i, _)| i == at);
        let has = |classes: u64, class: usize| classes >> class & 1 != 0;
        let mut of = [None; HOLDS.len()];
        for c in (1..0x1_ffff).filter_map(char::from_u32) {
            of[break_property(c as u32) as usize].get_or_insert(c);
        }
        let all: Vec<char> = of.into_iter().flatten().collect();
        let mut rows = [0; HOLDS.len()];
        for &a in &all {
            for &b in &all {
                let holds = !breaks(&format!("x{a}{b}"), 1 + a.len_utf8());
                rows[break_property(a as u32) as usize] |=
                    u64::from(holds) << break_property(b as u32) as u8;
            }
            let class = break_property(a as u32) as usize;
            let after = format!("x\u{2060}\u{fffc}{a}");
            assert_eq!(has(HOLDS_PADDING_BEFORE, class), !breaks(&after, 7));
        }
        assert!(rows == HOLDS, "{rows:#013x?}");
        let mut before = vec![String::new()];
        for &p in &all {
            before.push(p.to_string());
            before.extend(all.iter().map(|q| format!("{q}{p}")));
        }
        for before in &before {
            let last = before.chars().next_back().map(|c| break_property(c as u32));
            for &a in &all {
                let class = break_property(a as u32);
                let hebrew = matches!(last, Some(HebrewLetter | CombiningMark | ZeroWidthJoiner));
                if matches!(class, CombiningMark | Space)
                    || (matches!(class, Hyphen | After) && hebrew)
                {
                    continue;
                }
                let mut text = format!("{before}{a}");
                let at = text.len();
                text.push(ATTACHMENT_CHAR);
                assert_eq!(
                    has(HOLDS_PADDING_AFTER, class as usize),
                    !breaks(&text, at),
                    "{text:?}"
                );
                for &b in &all {
                    if class == RegionalIndicator && break_property(b as u32) == class {
                        continue;
                    }
                    text.truncate(at);
                    text.push(b);
                    let holds = has(HOLDS[class as usize], break_property(b as u32) as usize);
                    assert_eq!(holds, !breaks(&text, at), "{text:?}");
                }
            }
        }
    }

    #[test]
    fn a_kept_layout_overwritten_in_a_full_generation_keeps_the_older_ones() {
        let mut cache = MeasureCache::<()>::default();
        let text = Arc::new(AttributedText::default());
        let options = TextOptions::default();
        let boxed = Size::new(Points(10.0), Points(10.0));
        let layout = || TextLayout(Arc::new(()));
        let key = |hash| MeasureCache::<()>::laid_key(hash, boxed);
        // One generation of keys fills it; another pushes it to the older one.
        let n = MeasureCache::<()>::LAYOUTS as u64;
        for hash in (0..n).chain(10_000..10_000 + n) {
            cache.insert_laid(hash, boxed, &text, &options, layout());
        }
        assert!(cache.laid.contains_key(&key(10_000 + n - 1)));
        assert!(cache.laid_previous.contains_key(&key(0)));
        // Overwriting a layout of the full current generation takes no new place.
        cache.insert_laid(10_000, boxed, &text, &options, layout());
        assert_eq!(
            (cache.laid.len(), cache.laid_previous.len()),
            (n as usize, n as usize)
        );
        assert!(
            cache.laid_previous.contains_key(&key(0)),
            "the older generation stands"
        );
        // A new key does push it out, from both generations.
        cache.insert_laid(20_000, boxed, &text, &options, layout());
        assert_eq!(
            (cache.laid.len(), cache.laid_previous.len()),
            (1, n as usize)
        );
        assert!(!cache.laid_previous.contains_key(&key(0)));
        assert!(!cache.laid.contains_key(&key(0)));
    }

    #[test]
    fn a_size_overwritten_in_a_full_generation_keeps_the_older_ones() {
        let mut cache = MeasureCache::<()>::default();
        let size = Size::new(Points(1.0), Points(1.0));
        // One generation of keys fills it; another pushes it to the older one.
        let n = MeasureCache::<()>::GENERATION as u64;
        for hash in (0..n).chain(10_000..10_000 + n) {
            cache.insert(hash, None, size);
        }
        assert_eq!(
            (cache.current.len(), cache.previous.len()),
            (n as usize, n as usize)
        );
        // Overwriting a size of the full current generation takes no new place.
        cache.insert(10_000, None, Size::new(Points(2.0), Points(2.0)));
        assert_eq!(
            (cache.current.len(), cache.previous.len()),
            (n as usize, n as usize)
        );
        assert!(
            cache
                .previous
                .contains_key(&MeasureCache::<()>::key(0, None)),
            "the older generation stands"
        );
        // A new key does push it out. Checked without `get`: a hit there
        // promotes its key and pushes the generation out by itself.
        cache.insert(20_000, None, size);
        assert_eq!((cache.current.len(), cache.previous.len()), (1, n as usize));
        assert!(
            !cache
                .previous
                .contains_key(&MeasureCache::<()>::key(1, None))
        );
    }

    #[test]
    fn shared_prepared_states_match_their_text_and_stay_bounded() {
        let red = Arc::new(AttributedText {
            text: "label".into(),
            spans: vec![TextSpan {
                start: 0,
                end: 5,
                style: ResolvedTextStyle {
                    color: Color(0xff00_00ff),
                    ..Default::default()
                },
            }],
            ..Default::default()
        });
        let mut blue = (*red).clone();
        blue.spans[0].style.color = Color(0x0000_ffff);
        let blue = Arc::new(blue);
        let (alignments, options) = (AttachmentAlignments::default(), TextOptions::default());
        let mut shared = SharedPrepared::<u32>::default();
        let key = red.layout_hash();
        shared.insert(key, &red, &alignments, &options, &std::rc::Rc::new(7));
        assert_eq!(
            shared
                .get(key, &red, &alignments, &options, false)
                .as_deref(),
            Some(&7)
        );
        // Another color: the same state only where colors are drawn from
        // the text.
        assert!(
            shared
                .get(key, &blue, &alignments, &options, false)
                .is_none()
        );
        assert_eq!(
            shared
                .get(key, &blue, &alignments, &options, true)
                .as_deref(),
            Some(&7)
        );
        // Other options are another preparation.
        let indented = TextOptions::default().indent(px(4.0));
        assert!(
            shared
                .get(key, &red, &alignments, &indented, true)
                .is_none()
        );
        assert_eq!(shared.hits, 2);

        for i in 0..1000u64 {
            shared.insert(i, &red, &alignments, &options, &std::rc::Rc::new(0));
        }
        assert!(shared.len() <= 2 * SharedPrepared::<u32>::GENERATION);
        shared.clear();
        assert_eq!(shared.len(), 0);
    }

    #[test]
    fn push_merges_and_counts_utf16() {
        let mut t = AttributedText::default();
        let a = ResolvedTextStyle::default();
        let b = ResolvedTextStyle {
            font_weight: 700,
            ..a
        };
        t.push("ab", a);
        t.push("", b);
        t.push("😀", a);
        t.push("c", b);
        assert_eq!(t.text, "ab😀c");
        assert_eq!(t.spans.len(), 2);
        assert_eq!((t.spans[0].start, t.spans[0].end), (0, 4));
        assert_eq!((t.spans[1].start, t.spans[1].end), (4, 5));
    }

    #[test]
    fn a_direct_text_falls_back_to_its_first_span_until_the_root_strut_is_set() {
        let small = ResolvedTextStyle {
            font_size: px(12.6),
            line_height: px(20.475),
            ..Default::default()
        };
        let root = ResolvedTextStyle {
            font_size: px(14.0),
            line_height: px(22.75),
            ..Default::default()
        };
        let mut text = AttributedText::default();
        text.push("`code`", small);
        text.push(" body", root);

        let fallback = text.paragraph_strut_or_first();
        assert_eq!(fallback.font_size, small.font_size);
        assert_eq!(fallback.line_height, small.line_height);

        text.paragraph_strut = Some(root);
        let explicit = text.paragraph_strut_or_first();
        assert_eq!(explicit.font_size, root.font_size);
        assert_eq!(explicit.line_height, root.line_height);

        // An explicit zero is meaningful too: the core can say the root has
        // no fixed line height even when the first span has one.
        text.paragraph_strut = Some(ResolvedTextStyle {
            line_height: Points::ZERO,
            ..root
        });
        assert_eq!(text.paragraph_strut_or_first().line_height, Points::ZERO);
    }

    #[test]
    fn only_the_root_struts_layout_metrics_compare() {
        let root = ResolvedTextStyle {
            color: Color(0xff00_00ff),
            font_size: px(14.0),
            line_height: px(22.75),
            letter_spacing: px(2.0),
            decoration: TextDecoration {
                underline: true,
                line_through: false,
            },
            ..Default::default()
        };
        let mut a = AttributedText::default();
        a.push("hello", root);
        a.paragraph_strut = Some(root);
        let mut b = a.clone();
        b.paragraph_strut = Some(ResolvedTextStyle {
            color: Color(0x0000_ffff),
            letter_spacing: Points::ZERO,
            decoration: TextDecoration::default(),
            transform: TextTransform::Uppercase,
            hidden: true,
            ..root
        });

        assert!(a.layout_eq(&b));
        assert_eq!(a.layout_hash(), b.layout_hash());
        assert!(a.rendering_eq(&b));
        assert!(a.same_but_colors(&b));

        let mut c = b.clone();
        c.paragraph_strut.as_mut().unwrap().font_weight = 700;
        assert!(!a.layout_eq(&c));
        assert_ne!(a.layout_hash(), c.layout_hash());
        assert!(!a.rendering_eq(&c));
        assert!(!a.same_but_colors(&c));
    }

    #[test]
    fn font_features_are_part_of_text_measurement_identity() {
        let style = ResolvedTextStyle {
            font_feature_settings: FontFeatureSettings::new(&[(*b"tnum", 1), (*b"liga", 0)])
                .unwrap(),
            ..Default::default()
        };
        let mut a = AttributedText::default();
        a.push("123", style);
        a.paragraph_strut = Some(style);
        let mut b = a.clone();
        b.spans[0].style.font_feature_settings =
            FontFeatureSettings::parse("'liga' off, 'tnum'").unwrap();
        assert!(a.layout_eq(&b));
        assert_eq!(a.layout_hash(), b.layout_hash());
        b.spans[0].style.font_feature_settings = FontFeatureSettings::default();
        assert!(!a.layout_eq(&b));
        assert_ne!(a.layout_hash(), b.layout_hash());
        b = a.clone();
        b.paragraph_strut.as_mut().unwrap().font_feature_settings = FontFeatureSettings::default();
        assert!(!a.layout_eq(&b));
        assert_ne!(a.layout_hash(), b.layout_hash());
    }

    #[test]
    fn font_axes_are_part_of_text_measurement_identity() {
        let style = ResolvedTextStyle {
            font_variation_settings: FontVariationSettings::parse("'wdth' 75, 'GRAD' 150").unwrap(),
            ..Default::default()
        };
        let mut a = AttributedText::default();
        a.push("123", style);
        let mut b = a.clone();
        b.spans[0].style.font_variation_settings =
            FontVariationSettings::parse("'GRAD' 150.0, 'wdth' 75").unwrap();
        assert!(a.layout_eq(&b));
        assert_eq!(a.layout_hash(), b.layout_hash());
        b.spans[0].style.font_variation_settings = Default::default();
        assert!(!a.layout_eq(&b));
        assert_ne!(a.layout_hash(), b.layout_hash());
    }

    #[test]
    fn italic_text_keeps_color_emoji_upright() {
        let italic = ResolvedTextStyle {
            italic: true,
            ..Default::default()
        };
        let runs = |s: &str| {
            let mut t = AttributedText::default();
            t.push(s, italic);
            let units: Vec<u16> = t.text.encode_utf16().collect();
            t.spans
                .iter()
                .map(|s| {
                    let text = String::from_utf16(&units[s.start as usize..s.end as usize]);
                    (text.unwrap(), s.style.italic)
                })
                .collect::<Vec<_>>()
        };
        let run = |s: &str, italic: bool| (s.to_owned(), italic);
        assert_eq!(
            runs("斜体 abc 😀😀 end"),
            [
                run("斜体 abc ", true),
                run("😀😀", false),
                run(" end", true)
            ]
        );
        // Sequences stay whole: ZWJ, skin tone, flag, keycap, U+FE0F.
        assert_eq!(runs("👩‍💻👍🏽🇨🇳#️⃣❤️"), [run("👩‍💻👍🏽🇨🇳#️⃣❤️", false)]);
        // Text presentation by default, or asked for with U+FE0E.
        assert_eq!(runs("© ❤ ☺ 😀\u{FE0E}"), [run("© ❤ ☺ 😀\u{FE0E}", true)]);

        // Upright text is one run, and pushes merge across the emoji.
        let mut t = AttributedText::default();
        t.push("a😀", ResolvedTextStyle::default());
        assert_eq!(t.spans.len(), 1);
        t.push("😀", italic);
        t.push("b", italic);
        assert_eq!(t.spans.len(), 2);
        assert_eq!((t.spans[0].end, t.spans[1].start), (5, 5));
    }

    #[test]
    fn color_does_not_affect_layout_identity() {
        let mut a = AttributedText::default();
        a.push("hello", ResolvedTextStyle::default());
        let mut b = AttributedText::default();
        b.push(
            "hello",
            ResolvedTextStyle {
                color: Color(0xff00_00ff),
                ..Default::default()
            },
        );
        assert_ne!(a, b);
        assert!(a.layout_eq(&b));
        assert_eq!(a.layout_hash(), b.layout_hash());
        let mut c = b.clone();
        c.spans[0].style.font_size = px(15.0);
        assert!(!a.layout_eq(&c));
        assert_ne!(a.layout_hash(), c.layout_hash());
    }

    #[test]
    fn layout_identity_coalesces_decorative_and_hidden_spans() {
        let base = ResolvedTextStyle::default();
        let mut whole = AttributedText {
            paragraph_strut: Some(base),
            ..Default::default()
        };
        whole.push("hello", base);
        assert_eq!(whole.spans.len(), 1);

        let mut split = AttributedText {
            paragraph_strut: Some(base),
            ..Default::default()
        };
        split.push(
            "h",
            ResolvedTextStyle {
                color: Color(0xff00_00ff),
                ..base
            },
        );
        split.push("e", base.hide());
        split.push(
            "l",
            ResolvedTextStyle {
                decoration: TextDecoration {
                    underline: true,
                    line_through: false,
                },
                decoration_color: Some(Color(0x00ff_00ff)),
                decoration_style: DecorationStyle::Dashed,
                decoration_thickness: Some(px(2.0)),
                underline_offset: Some(px(1.5)),
                ..base
            },
        );
        split.push(
            "l",
            ResolvedTextStyle {
                decoration: TextDecoration {
                    underline: false,
                    line_through: true,
                },
                background: Some(TextBackground {
                    color: Color(0x1122_33ff),
                    radius: px(3.0),
                    node: 7,
                    top: px(1.0),
                    bottom: px(1.0),
                }),
                ..base
            },
        );
        split.push(
            "o",
            ResolvedTextStyle {
                font_smoothing: Some(FontSmoothing::Antialiased),
                ..base.hide()
            },
        );
        assert_eq!(split.spans.len(), 5);
        // Without engine opt-in (`merge_paint_spans = false`), span boundaries stay distinct.
        assert!(!whole.layout_eq(&split));
        assert!(!split.layout_eq(&whole));
        assert_ne!(whole.layout_hash(), split.layout_hash());
        // With `merge_paint_spans = true`, paint-only and hidden splits coalesce.
        assert!(whole.layout_eq_for(&split, true));
        assert!(split.layout_eq_for(&whole, true));
        assert_eq!(whole.layout_hash_for(true), split.layout_hash_for(true));

        // Revealing hidden letters one by one moves and merges span joints
        // without changing layout identity or hash when coalescing is enabled.
        for revealed in 0..=5 {
            let mut step = AttributedText {
                paragraph_strut: Some(base),
                ..Default::default()
            };
            step.push(&"hello"[..revealed], base);
            step.push(&"hello"[revealed..], base.hide());
            assert!(whole.layout_eq_for(&step, true));
            assert_eq!(whole.layout_hash_for(true), step.layout_hash_for(true));
        }

        // Empty spans in a directly constructed text are skipped, and `-0.0`
        // hashes identically to `+0.0`.
        let neg_zero = ResolvedTextStyle {
            font_size: px(14.0),
            line_height: Points(-0.0),
            letter_spacing: Points(-0.0),
            baseline_shift: Points(-0.0),
            ..base
        };
        let with_empty = AttributedText {
            text: "hello".into(),
            paragraph_strut: Some(ResolvedTextStyle {
                line_height: Points(-0.0),
                ..base
            }),
            spans: vec![
                TextSpan {
                    start: 0,
                    end: 0,
                    style: ResolvedTextStyle {
                        font_weight: 700,
                        ..base
                    },
                },
                TextSpan {
                    start: 0,
                    end: 2,
                    style: neg_zero,
                },
                TextSpan {
                    start: 2,
                    end: 2,
                    style: ResolvedTextStyle {
                        font_size: px(24.0),
                        ..base
                    },
                },
                TextSpan {
                    start: 2,
                    end: 5,
                    style: neg_zero.hide(),
                },
                TextSpan {
                    start: 5,
                    end: 5,
                    style: base,
                },
            ],
            ..Default::default()
        };
        assert!(whole.layout_eq_for(&with_empty, true));
        assert_eq!(
            whole.layout_hash_for(true),
            with_empty.layout_hash_for(true)
        );
        // Even without coalescing, `-0.0` matches `+0.0` for identical span shapes.
        let mut neg_whole = AttributedText {
            paragraph_strut: Some(ResolvedTextStyle {
                line_height: Points(-0.0),
                ..base
            }),
            ..Default::default()
        };
        neg_whole.push("hello", neg_zero);
        assert!(whole.layout_eq(&neg_whole));
        assert_eq!(whole.layout_hash(), neg_whole.layout_hash());

        let mut att_pos = whole.clone();
        att_pos.attachments.push(TextAttachment {
            index: 1,
            width: Points::ZERO,
            height: px(4.0),
        });
        let mut att_neg = whole.clone();
        att_neg.attachments.push(TextAttachment {
            index: 1,
            width: Points(-0.0),
            height: px(4.0),
        });
        assert!(att_pos.layout_eq(&att_neg));
        assert_eq!(att_pos.layout_hash(), att_neg.layout_hash());
        assert!(att_pos.layout_eq_for(&att_neg, true));
        assert_eq!(att_pos.layout_hash_for(true), att_neg.layout_hash_for(true));
    }

    #[test]
    fn layout_identity_distinguishes_metric_runs_and_gaps() {
        let base = ResolvedTextStyle::default();
        let mut whole = AttributedText {
            paragraph_strut: Some(base),
            ..Default::default()
        };
        whole.push("hello", base);

        let variants = [
            ResolvedTextStyle {
                font_size: px(16.0),
                ..base
            },
            ResolvedTextStyle {
                font_weight: 700,
                ..base
            },
            ResolvedTextStyle {
                line_height: px(22.0),
                ..base
            },
            ResolvedTextStyle {
                font_family: Some(FontFamily::new("Mono")),
                ..base
            },
            ResolvedTextStyle {
                italic: true,
                ..base
            },
            ResolvedTextStyle {
                letter_spacing: px(1.0),
                ..base
            },
            ResolvedTextStyle {
                font_variant: FontVariant(FontVariant::SMALL_CAPS),
                ..base
            },
            ResolvedTextStyle {
                font_feature_settings: FontFeatureSettings::parse("'tnum'").unwrap(),
                ..base
            },
            ResolvedTextStyle {
                font_variation_settings: FontVariationSettings::parse("'wdth' 75").unwrap(),
                ..base
            },
            ResolvedTextStyle {
                baseline_shift: px(2.0),
                ..base
            },
        ];
        for changed in variants {
            let mut mixed = AttributedText {
                paragraph_strut: Some(base),
                ..Default::default()
            };
            mixed.push("he", base);
            mixed.push("llo", changed);
            assert!(!whole.layout_eq(&mixed), "metric change must not coalesce");
            assert!(!mixed.layout_eq(&whole), "symmetric");
            assert_ne!(whole.layout_hash(), mixed.layout_hash());
            assert!(!whole.layout_eq_for(&mixed, true));
            assert_ne!(whole.layout_hash_for(true), mixed.layout_hash_for(true));
        }

        // Non-contiguous spans with a gap never coalesce across the gap.
        let gapped = AttributedText {
            text: "hello".into(),
            paragraph_strut: Some(base),
            spans: vec![
                TextSpan {
                    start: 0,
                    end: 2,
                    style: base,
                },
                TextSpan {
                    start: 3,
                    end: 5,
                    style: base,
                },
            ],
            ..Default::default()
        };
        assert!(!whole.layout_eq(&gapped));
        assert!(!gapped.layout_eq(&whole));
        assert_ne!(whole.layout_hash(), gapped.layout_hash());
        assert!(!whole.layout_eq_for(&gapped, true));
        assert_ne!(whole.layout_hash_for(true), gapped.layout_hash_for(true));

        // A shorter span list never matches a longer one sharing its prefix.
        let short = AttributedText {
            text: "hello".into(),
            paragraph_strut: Some(base),
            spans: vec![TextSpan {
                start: 0,
                end: 2,
                style: base,
            }],
            ..Default::default()
        };
        assert!(!short.layout_eq(&gapped));
        assert!(!gapped.layout_eq(&short));
        assert_ne!(short.layout_hash(), gapped.layout_hash());
        assert!(!short.layout_eq_for(&gapped, true));
        assert_ne!(short.layout_hash_for(true), gapped.layout_hash_for(true));
    }

    #[test]
    fn measure_cache_is_bounded_and_promotes() {
        let mut cache = MeasureCache::<()>::default();
        cache.insert(1, Some(px(100.0)), size(px(1.0), px(1.0)));
        for i in 0..10_000u64 {
            cache.insert(1000 + i, None, Size::default());
            // Keep entry 1 hot: every lookup promotes it.
            assert!(cache.get(1, Some(px(100.0))).is_some());
            assert!(cache.len() <= 2 * MeasureCache::<()>::GENERATION);
        }
        assert!(cache.get(1, Some(px(99.0))).is_none());
        assert!(cache.get(1000, None).is_none(), "cold entries are evicted");
    }

    /// An attachment with a baseline of its own stands on the line's by it
    /// (the first baseline of the text in it), and the line reserves what reaches past each
    /// side; the other alignments place its box, whatever is in it.
    #[test]
    fn an_attachments_own_baseline_stands_on_the_lines() {
        let font = FontExtent::new(px(10.0), px(3.0), px(5.0));
        let a = TextAttachment {
            index: 4,
            width: px(30.0),
            height: px(20.0),
        };
        let mut alignments = AttachmentAlignments::default();
        assert_eq!(alignments.ascent(&a, font), px(20.0));
        alignments.set_baseline(4, Some(px(14.0)));
        assert!(!alignments.is_empty());
        assert_eq!(alignments.baseline(4), Some(px(14.0)));
        assert_eq!(alignments.baseline(5), None);
        assert_eq!(alignments.ascent(&a, font), px(14.0));
        assert_eq!(alignments.extent(&a, font), (px(14.0), px(6.0)));
        // Never past its own box.
        alignments.set_baseline(4, Some(px(25.0)));
        assert_eq!(alignments.extent(&a, font), (px(20.0), px(0.0)));
        alignments.set_baseline(4, Some(px(14.0)));
        alignments.set(4, VerticalAlign::TextTop);
        assert_eq!(alignments.ascent(&a, font), px(10.0));
        alignments.set(4, VerticalAlign::Baseline);
        alignments.set_baseline(4, None);
        assert!(alignments.is_empty());
        // A text's layout is another with it.
        let text = AttributedText::default();
        let plain = alignments.layout_hash(&text);
        alignments.set_baseline(4, Some(px(14.0)));
        assert_ne!(alignments.layout_hash(&text), plain);
    }

    #[test]
    fn attachments_sit_in_their_line_by_vertical_align() {
        // A font 10 above and 3 below the baseline, x height 5; a 20 pt
        // tall attachment.
        let font = FontExtent::new(px(10.0), px(3.0), px(5.0));
        let at = || TextAttachment {
            index: 0,
            width: px(8.0),
            height: px(20.0),
        };
        let place = |align| {
            let a = at();
            (a.ascent(font, align), a.extent(font, align))
        };
        // Bottom on the baseline: all of it above.
        assert_eq!(
            place(VerticalAlign::Baseline),
            (px(20.0), (px(20.0), px(0.0)))
        );
        // Top at the font's top: 10 above, 10 below (the line grows down).
        assert_eq!(
            place(VerticalAlign::TextTop),
            (px(10.0), (px(10.0), px(10.0)))
        );
        // Bottom at the font's bottom (Android's `ImageSpan` default).
        assert_eq!(
            place(VerticalAlign::TextBottom),
            (px(17.0), (px(17.0), px(3.0)))
        );
        // Middle 2.5 above the baseline.
        assert_eq!(
            place(VerticalAlign::Middle),
            (px(12.5), (px(12.5), px(7.5)))
        );
        // Smaller than the font: what it does not reach reserves nothing.
        let small = TextAttachment {
            height: px(4.0),
            ..at()
        };
        assert_eq!(small.ascent(font, VerticalAlign::TextTop), px(10.0));
        assert_eq!(
            small.extent(font, VerticalAlign::TextTop),
            (px(10.0), px(0.0))
        );
        let small = TextAttachment {
            height: px(2.0),
            ..at()
        };
        assert_eq!(small.ascent(font, VerticalAlign::TextBottom), px(-1.0));
        assert_eq!(
            small.extent(font, VerticalAlign::TextBottom),
            (px(0.0), px(3.0))
        );
    }

    /// The headless engine's first baseline is the bottom of its first
    /// line, where it draws it, at any width.
    #[test]
    fn approx_engine_has_its_first_baseline_at_its_first_lines_bottom() {
        let engine = ApproxTextEngine;
        let mut t = AttributedText::default();
        t.push(
            "a long line\nand another",
            ResolvedTextStyle {
                font_size: px(10.0),
                ..ResolvedTextStyle::default()
            },
        );
        let prepared = engine.prepare(&t);
        let layout = engine.layout(&prepared, engine.measure(&prepared, None));
        let line = engine.lines(&layout).remove(0);
        for width in [px(20.0), px(1000.0)] {
            assert_eq!(
                engine.first_baseline(&prepared, width),
                Some(line.y + line.ascender)
            );
        }
        assert_eq!(engine.first_baseline(&prepared, px(20.0)), Some(px(12.0)));
    }

    #[test]
    fn approx_engine_honors_line_height_and_multiple() {
        let engine = ApproxTextEngine;
        let mut explicit = AttributedText::default();
        explicit.push(
            "ab\ncd",
            ResolvedTextStyle {
                font_size: px(10.0),
                line_height: px(24.0),
                ..ResolvedTextStyle::default()
            },
        );
        let prepared = engine.prepare(&explicit);
        let measured = engine.measure(&prepared, None);
        assert_eq!(measured, size(px(11.0), px(48.0)));
        let laid = engine.layout(&prepared, measured);
        let line = engine.lines(&laid).remove(0);
        // Natural ascent = 12, line = 24, half-leading = 6 => ascender 18, descender 6.
        assert_eq!(line.height, px(24.0));
        assert_eq!(line.ascender, px(18.0));
        assert_eq!(line.descender, px(6.0));
        assert_eq!(engine.first_baseline(&prepared, px(50.0)), Some(px(18.0)));
        assert_eq!(
            engine.first_baseline(&prepared, px(50.0)),
            Some(line.y + line.ascender)
        );

        let mut multiple = AttributedText::default();
        multiple.push(
            "ab",
            ResolvedTextStyle {
                font_size: px(10.0),
                line_height_multiple: 2.0,
                ..ResolvedTextStyle::default()
            },
        );
        let mp = engine.prepare(&multiple);
        assert_eq!(engine.measure(&mp, None), size(px(11.0), px(20.0)));

        // Mixed spans take the tallest resolved line height.
        let mut mixed = AttributedText::default();
        mixed.push(
            "a",
            ResolvedTextStyle {
                font_size: px(10.0),
                line_height: px(16.0),
                ..ResolvedTextStyle::default()
            },
        );
        mixed.push(
            "b",
            ResolvedTextStyle {
                font_size: px(12.0),
                line_height: px(30.0),
                ..ResolvedTextStyle::default()
            },
        );
        let mp_mixed = engine.prepare(&mixed);
        assert_eq!(engine.measure(&mp_mixed, None).height, px(30.0));

        // Unspaced mixed font sizes resolve both advance and natural ascent
        // from the largest span, matching offscreen estimates.
        let mut mixed_fonts = AttributedText::default();
        mixed_fonts.push(
            "a",
            ResolvedTextStyle {
                font_size: px(10.0),
                ..ResolvedTextStyle::default()
            },
        );
        mixed_fonts.push(
            "b",
            ResolvedTextStyle {
                font_size: px(20.0),
                ..ResolvedTextStyle::default()
            },
        );
        let mp_fonts = engine.prepare(&mixed_fonts);
        assert_eq!(engine.measure(&mp_fonts, None), size(px(22.0), px(24.0)));
        assert_eq!(engine.first_baseline(&mp_fonts, px(50.0)), Some(px(24.0)));

        // Default prepared state matches an empty `AttributedText`, and zero
        // font sizes clamp to at least 1 pt.
        assert_eq!(
            engine.measure(&ApproxPrepared::default(), None),
            engine.measure(&engine.prepare(&AttributedText::default()), None)
        );
        assert_eq!(
            ResolvedTextStyle {
                font_size: Points::ZERO,
                ..ResolvedTextStyle::default()
            }
            .approx_line_height(),
            px(1.2)
        );
    }

    #[test]
    fn approx_engine_places_aligned_attachments() {
        let engine = ApproxTextEngine;
        let style = ResolvedTextStyle {
            font_size: px(10.0),
            ..ResolvedTextStyle::default()
        };
        let y = |align| {
            let mut t = AttributedText::default();
            t.push("ab", style);
            let mut alignments = AttachmentAlignments::default();
            alignments.push(&mut t, size(px(8.0), px(6.0)), align, style);
            let prepared = engine.prepare_aligned(&t, &alignments);
            let layout = engine.layout(&prepared, size(px(100.0), px(12.0)));
            engine.attachments(&layout)[0].map(|p| (p.x, p.y))
        };
        // A 12 pt line with its baseline at the bottom, x height 5.
        assert_eq!(y(VerticalAlign::Baseline), Some((px(11.0), px(6.0))));
        assert_eq!(y(VerticalAlign::TextTop), Some((px(11.0), px(0.0))));
        assert_eq!(y(VerticalAlign::TextBottom), Some((px(11.0), px(6.0))));
        assert_eq!(y(VerticalAlign::Middle), Some((px(11.0), px(6.5))));
    }

    #[test]
    fn approx_engine_keeps_adjacent_inline_views_apart() {
        let engine = ApproxTextEngine;
        let style = ResolvedTextStyle {
            font_size: px(10.0),
            ..ResolvedTextStyle::default()
        };
        let mut text = AttributedText::default();
        text.push("😀", style);
        text.push_attachment(size(px(70.), px(6.)), style);
        text.push(" ", style);
        text.push_attachment(size(px(45.), px(6.)), style);
        let prepared = engine.prepare(&text);
        let natural = engine.measure(&prepared, None);
        assert_eq!(natural, size(px(126.), px(12.)));
        let layout = engine.layout(&prepared, natural);
        assert_eq!(
            engine.attachments(&layout),
            [Some(point(px(5.5), px(6.))), Some(point(px(81.), px(6.)))]
        );
        let wrapped = engine.measure(&prepared, Some(px(100.)));
        assert_eq!(wrapped, size(px(100.), px(24.)));
        let layout = engine.layout(&prepared, wrapped);
        assert_eq!(engine.attachments(&layout)[1], Some(point(px(0.), px(18.))));
    }

    #[test]
    fn approx_engine_places_attachments_on_the_lines_they_wrap_to() {
        let engine = ApproxTextEngine;
        let style = ResolvedTextStyle {
            font_size: px(10.0),
            ..ResolvedTextStyle::default()
        };
        // Characters 5.5 wide, lines 12 tall; an 8×6 attachment sits 6
        // below its line's top.
        let place = |text: &str, width: f32, max_lines: u32| {
            let mut t = AttributedText::default();
            t.push(text, style);
            t.push_attachment(size(px(8.0), px(6.0)), style);
            t.push("z", style);
            t.max_lines = max_lines;
            let prepared = engine.prepare(&t);
            let measured = engine.measure(&prepared, Some(px(width)));
            let layout = engine.layout(&prepared, size(px(width), measured.height));
            engine.attachments(&layout)[0].map(|p| (p.x, p.y))
        };
        // On one line where it fits.
        assert_eq!(place("abcd", 100.0, 0), Some((px(22.0), px(6.0))));
        // Ten characters before it in a box of 22: 55 points of text run
        // on to a third line, 11 in.
        assert_eq!(place("abcdefghij", 22.0, 0), Some((px(11.0), px(30.0))));
        // After a line break, on the line after the wrapped first one.
        assert_eq!(place("abcdefghij\nab", 22.0, 0), Some((px(11.0), px(42.0))));
        // On a line past the limit: cut off.
        assert_eq!(place("abcdefghij", 22.0, 2), None);
        // A character two UTF-16 units long counts once.
        assert_eq!(place("a😀b", 100.0, 0), Some((px(16.5), px(6.0))));
    }

    /// As the platforms' engines do: a line is as tall as the view in it
    /// needs, and what comes after it moves down.
    #[test]
    fn approx_engine_makes_room_for_a_tall_inline_view() {
        let engine = ApproxTextEngine;
        // Characters 5.5 wide in lines 24 tall, their baseline 18 down.
        let style = ResolvedTextStyle {
            font_size: px(10.0),
            line_height: px(24.0),
            ..ResolvedTextStyle::default()
        };
        // An 8×20 view after `before` in a box of 22, and a line after it:
        // the text's height, the view's top, and the first line's baseline
        // and height.
        let lay_out = |before: &str, align, max_lines: u32| {
            let mut t = AttributedText::default();
            t.push(before, style);
            let mut alignments = AttachmentAlignments::default();
            alignments.push(&mut t, size(px(8.0), px(20.0)), align, style);
            t.push("\nz", style);
            t.max_lines = max_lines;
            let prepared = engine.prepare_aligned(&t, &alignments);
            let measured = engine.measure(&prepared, Some(px(22.0)));
            let layout = engine.layout(&prepared, measured);
            (
                measured.height,
                engine.attachments(&layout)[0].map(|p| p.y),
                engine.first_baseline(&prepared, px(22.0)),
                engine.lines(&layout)[0].height,
            )
        };
        // 20 above the baseline: 2 past the line's top.
        assert_eq!(
            lay_out("ab", VerticalAlign::Baseline, 0),
            (px(50.0), Some(px(0.0)), Some(px(20.0)), px(26.0))
        );
        // 12.5 above it and 7.5 below: 1.5 past the line's bottom.
        assert_eq!(
            lay_out("ab", VerticalAlign::Middle, 0),
            (px(49.5), Some(px(5.5)), Some(px(18.0)), px(25.5))
        );
        // On the second line of three, then on one that is cut off.
        assert_eq!(
            lay_out("abcdef", VerticalAlign::Baseline, 0),
            (px(74.0), Some(px(24.0)), Some(px(18.0)), px(24.0))
        );
        assert_eq!(
            lay_out("abcdef", VerticalAlign::Baseline, 1),
            (px(24.0), None, Some(px(18.0)), px(24.0))
        );
        // The baseline of a line shorter than its font is past its bottom,
        // 10 down in 8 here, and so is what stands on it. That leaves the line
        // as it is: the empty attachment of a span's padding, and a view that
        // is not past its top.
        let tight = ResolvedTextStyle {
            line_height: px(8.0),
            ..style
        };
        let tight_line = |height: f32| {
            let mut t = AttributedText::default();
            t.push("ab", tight);
            t.push_attachment(size(px(4.0), px(height)), tight);
            let prepared = engine.prepare(&t);
            let measured = engine.measure(&prepared, None);
            let line = engine.lines(&engine.layout(&prepared, measured)).remove(0);
            assert_eq!(line.height, measured.height);
            (line.height, line.ascender, line.descender)
        };
        assert_eq!(tight_line(0.0), (px(8.0), px(10.0), px(0.0)));
        assert_eq!(tight_line(6.0), (px(8.0), px(10.0), px(0.0)));
        assert_eq!(tight_line(20.0), (px(18.0), px(20.0), px(0.0)));
    }

    fn line(start: u32, end: u32, y: f32) -> TextLine {
        TextLine {
            start,
            end,
            x: px(0.0),
            y: px(y),
            width: px((end - start) as f32 * 10.0),
            height: px(20.0),
            ..TextLine::default()
        }
    }

    #[test]
    fn caret_positions_take_their_line_by_affinity() {
        // "abcd" wrapped after its 4th character, then a hard break and an
        // empty last line.
        let lines = [line(0, 4, 0.0), line(4, 9, 20.0), line(9, 9, 40.0)];
        let at = |o, a| TextPosition::new(o, a).line(&lines);
        assert_eq!(at(4, Affinity::Upstream), Some(0));
        assert_eq!(at(4, Affinity::Downstream), Some(1));
        assert_eq!(at(0, Affinity::Upstream), Some(0));
        assert_eq!(at(9, Affinity::Upstream), Some(1));
        assert_eq!(at(9, Affinity::Downstream), Some(2));
        assert_eq!(at(50, Affinity::Downstream), Some(2));
        assert_eq!(TextPosition::default().line(&[]), None);
    }

    /// An engine that only reports its lines (the defaults' hit testing).
    struct LinesOnly(Vec<TextLine>);

    impl TextEngine for LinesOnly {
        type Prepared = ();

        fn prepare(&self, _: &AttributedText) {}

        fn measure(&self, (): &(), _: Option<Points>) -> Size<Points> {
            Size::default()
        }

        fn layout(&self, (): &(), _: Size<Points>) -> TextLayout {
            TextLayout(Arc::new(()))
        }

        fn lines(&self, _: &TextLayout) -> Vec<TextLine> {
            self.0.clone()
        }
    }

    #[test]
    fn line_boundaries_agree_with_and_without_separators_in_the_ranges() {
        use Affinity::{Downstream, Upstream};
        for separator in [
            "\n", "\r", "\r\n", "\u{b}", "\u{c}", "\u{85}", "\u{2028}", "\u{2029}",
        ] {
            let mut text = AttributedText::default();
            text.push(&format!("😀 {separator}{separator}xy"), Default::default());
            let text = Arc::new(text);
            let n = utf16_len(separator);
            let second = 3 + n;
            let third = second + n;
            for included in 0..=n {
                let engine = std::rc::Rc::new(LinesOnly(vec![
                    line(0, 3 + included, 0.0),
                    line(second, second + included, 20.0),
                    line(third, third + 1, 40.0),
                    line(third + 1, third + 2, 60.0),
                ]));
                let layout = engine.layout(&(), Size::default());
                let g = TextGeometry::new(engine, layout, text.clone(), &[]);
                let lines = g.lines();
                let boundary = |i| TextGeometry::line_boundary(&lines, i).unwrap();
                assert_eq!(boundary(0).end, TextPosition::new(3, Upstream));
                assert_eq!(boundary(0).kind, TextLineBreak::Hard(n));
                assert_eq!(boundary(1).start, TextPosition::new(second, Downstream));
                assert_eq!(boundary(1).end, boundary(1).start);
                assert_eq!(boundary(1).kind, TextLineBreak::Hard(n));
                assert_eq!(boundary(2).kind, TextLineBreak::Soft);
                assert_eq!(boundary(2).end.offset, boundary(3).start.offset);
                assert_eq!(boundary(3).kind, TextLineBreak::End);
                for i in 0..lines.len() {
                    assert_eq!(boundary(i).start.line(&lines), Some(i));
                    assert_eq!(boundary(i).end.line(&lines), Some(i));
                }
                assert_eq!(TextGeometry::line_boundary(&lines, lines.len()), None);
            }
        }
    }

    #[test]
    fn line_boundaries_handle_the_last_reported_line() {
        let mut lines = [line(0, 1, 0.0)];
        lines[0].text = "\n".into();
        let boundary = TextGeometry::line_boundary(&lines, 0).unwrap();
        assert_eq!(boundary.kind, TextLineBreak::Hard(1));
        assert_eq!(boundary.end, boundary.start);
        lines[0].text = " ".into();
        let boundary = TextGeometry::line_boundary(&lines, 0).unwrap();
        assert_eq!(boundary.kind, TextLineBreak::End);
        assert_eq!(boundary.end.offset, 1);
        assert!(TextGeometry::line_boundary(&[], 0).is_none());
        for start in [0, 4] {
            let inconsistent = [lines[0].clone(), line(start, start, 20.0)];
            let boundary = TextGeometry::line_boundary(&inconsistent, 0).unwrap();
            assert_eq!(boundary.start, TextPosition::new(0, Affinity::Downstream));
            assert_eq!(boundary.end, TextPosition::new(1, Affinity::Upstream));
            assert_eq!(boundary.kind, TextLineBreak::End);
        }
        let mut short = [line(2, 3, 0.0)];
        short[0].text = "\r\n".into();
        let boundary = TextGeometry::line_boundary(&short, 0).unwrap();
        assert_eq!(boundary.start, TextPosition::new(2, Affinity::Downstream));
        assert_eq!(boundary.end, TextPosition::new(3, Affinity::Upstream));
        assert_eq!(boundary.kind, TextLineBreak::End);
    }

    #[test]
    fn line_boundaries_use_source_positions_around_padding() {
        let mut text = AttributedText::default();
        text.push(
            &format!("{ATTACHMENT_CHAR}a{ATTACHMENT_CHAR}\r\nb"),
            Default::default(),
        );
        let engine = std::rc::Rc::new(LinesOnly(vec![line(0, 5, 0.0), line(5, 6, 20.0)]));
        let layout = engine.layout(&(), Size::default());
        let g = TextGeometry::new(engine, layout, Arc::new(text), &[0, 2]);
        let lines = g.lines();
        assert_eq!(lines[0].text, "a\r\n");
        let first = TextGeometry::line_boundary(&lines, 0).unwrap();
        assert_eq!(first.end.offset, 1);
        assert_eq!(first.kind, TextLineBreak::Hard(2));
        assert_eq!(
            TextGeometry::line_boundary(&lines, 1).unwrap().start.offset,
            3
        );
    }

    #[test]
    fn line_only_engines_estimate_hits_carets_and_ranges() {
        let engine = LinesOnly(vec![line(0, 4, 0.0), line(4, 8, 20.0)]);
        let layout = engine.layout(&(), Size::default());
        // Past the end of the wrapped first line: its end, on that line.
        let end = engine.hit_test(&layout, point(px(70.0), px(5.0)));
        assert_eq!(end, TextPosition::new(4, Affinity::Upstream));
        assert_eq!(
            engine.caret_rect(&layout, end),
            Some(Bounds::new(
                point(px(40.0), px(0.0)),
                size(px(0.0), px(20.0))
            ))
        );
        assert_eq!(
            engine.caret_rect(&layout, TextPosition::new(4, Affinity::Downstream)),
            Some(Bounds::new(
                point(px(0.0), px(20.0)),
                size(px(0.0), px(20.0))
            ))
        );
        // Below the text: the last line, the nearest character edge.
        let below = engine.hit_test(&layout, point(px(16.0), px(90.0)));
        assert_eq!(below, TextPosition::new(6, Affinity::Downstream));
        let mut rects = Vec::new();
        engine.range_rects(&layout, 2..6, &mut rects);
        assert_eq!(
            rects,
            [
                Bounds::new(point(px(20.0), px(0.0)), size(px(20.0), px(20.0))),
                Bounds::new(point(px(0.0), px(20.0)), size(px(20.0), px(20.0))),
            ]
        );
        rects.clear();
        engine.range_rects(&layout, 3..3, &mut rects);
        assert!(rects.is_empty());
    }

    #[test]
    fn approx_engine_hit_tests_whole_characters() {
        let engine = ApproxTextEngine;
        let mut t = AttributedText::default();
        // Characters 5.5 wide; the emoji is two UTF-16 units (1..3).
        t.push(
            "a😀b",
            ResolvedTextStyle {
                font_size: px(10.0),
                ..ResolvedTextStyle::default()
            },
        );
        let layout = engine.layout(&engine.prepare(&t), size(px(100.0), px(12.0)));
        assert_eq!(engine.lines(&layout)[0].end, 4);
        let hit = |x| engine.hit_test(&layout, point(px(x), px(6.0))).offset;
        assert_eq!([hit(-3.0), hit(5.0), hit(11.5), hit(99.0)], [0, 1, 3, 4]);
        let caret_x = |o| {
            engine
                .caret_rect(&layout, TextPosition::new(o, Affinity::Downstream))
                .map(|b| b.origin.x)
        };
        // Inside the surrogate pair: at the emoji's start.
        assert_eq!(caret_x(2), Some(px(5.5)));
        assert_eq!(caret_x(3), Some(px(11.0)));
        assert_eq!(caret_x(9), Some(px(16.5)));
        let mut rects = Vec::new();
        engine.range_rects(&layout, 1..3, &mut rects);
        assert_eq!(
            rects,
            [Bounds::new(
                point(px(5.5), px(0.0)),
                size(px(5.5), px(12.0))
            )]
        );
    }

    // Without `woff-gate` every target links the decoder: a runtime that
    // never sets one (a wasm32 host other than the web runtime too)
    // decodes WOFF and WOFF2.
    #[cfg(not(feature = "woff-gate"))]
    #[test]
    fn woff_and_woff2_fonts_decompress_to_the_font_they_hold() {
        assert!(woff::decoder().is_some(), "the decoder is linked");
        let ttf: &[u8] =
            include_bytes!("../../../tests/compat/cases/layout/fonts/Pacifico-Regular.ttf");
        let face = |data: &[u8]| {
            use skrifa::{MetadataProvider as _, raw::TableProvider as _};
            let font = parse_font(data).expect("a font");
            let family = font_name(&font, skrifa::raw::types::NameId::FAMILY_NAME);
            (
                family,
                font.maxp().expect("maxp").num_glyphs(),
                font.charmap().map('P'),
            )
        };
        let original = face(ttf);
        assert_eq!(original.0.as_deref(), Some("Pacifico"));
        // TrueType comes back as it is.
        assert!(matches!(font_data(ttf), Ok(std::borrow::Cow::Borrowed(_))));
        for wrapped in [
            &include_bytes!("../../../tests/compat/cases/layout/fonts/Pacifico-Regular.woff")[..],
            &include_bytes!("../../../tests/compat/cases/layout/fonts/Pacifico-Regular.woff2")[..],
        ] {
            let data = font_data(wrapped).expect("decompressed");
            assert_eq!(face(&data), original);
        }
        assert!(font_data(b"wOF2 and nothing else").is_err());
        assert_eq!(font_family(ttf).as_deref(), Ok("Pacifico"));
        assert_eq!(
            font_family(include_bytes!(
                "../../../tests/compat/cases/layout/fonts/Pacifico-Regular.woff2"
            ))
            .as_deref(),
            Ok("Pacifico")
        );
        assert!(font_family(b"not a font").is_err());
    }

    #[test]
    fn empty_font_reports_zero_bytes() {
        let data_err = font_data(&[]).expect_err("empty font data must fail");
        assert!(
            data_err.contains("empty") && data_err.contains("0 bytes"),
            "{data_err}"
        );
        let family_err = font_family(&[]).expect_err("empty font family must fail");
        assert!(
            family_err.contains("empty") && family_err.contains("0 bytes"),
            "{family_err}"
        );
    }

    #[test]
    fn keep_font_keeps_each_file_once() {
        let mut fonts = Vec::new();
        assert!(keep_font(&mut fonts, b"a"));
        assert!(!keep_font(&mut fonts, b"a"));
        assert!(keep_font(&mut fonts, b"b"));
        assert_eq!(fonts, [b"a".to_vec(), b"b".to_vec()]);
    }

    /// A WOFF file of 68 bytes whose one table declares `length` bytes.
    fn forged_woff(length: u32) -> Vec<u8> {
        let mut data = Vec::new();
        data.extend(b"wOFF\0\x01\0\0");
        data.extend(68u32.to_be_bytes()); // length
        data.extend(1u16.to_be_bytes()); // numTables
        data.extend([0; 2]); // reserved
        data.extend(length.saturating_add(28).to_be_bytes()); // totalSfntSize
        data.extend([0; 24]); // versions, metadata, private data
        data.extend(b"glyf");
        data.extend(64u32.to_be_bytes()); // offset
        data.extend(4u32.to_be_bytes()); // compLength
        data.extend(length.to_be_bytes()); // origLength
        data.extend([0; 4]); // origChecksum
        data.extend([0x78, 0x9c, 0x03, 0x00]); // zlib
        data
    }

    #[test]
    fn a_woff_font_declaring_more_than_a_font_holds_is_refused_before_it_decompresses() {
        let forged = forged_woff(u32::MAX);
        let error = font_data(&forged).expect_err("refused");
        assert!(error.contains("declare"), "{error}");
        // A size a font may have goes on to `wuff`, which finds the table
        // does not hold it.
        let error = font_data(&forged_woff(1024)).expect_err("refused");
        assert!(error.contains("does not decompress"), "{error}");
        // So does a directory cut short, for `wuff` to report.
        assert!(matches!(woff::woff_tables_size(&forged[..56]), Ok(None)));
        assert!(font_data(&forged[..56]).is_err());
    }

    #[test]
    fn a_woff_font_whose_tables_share_data_larger_than_they_are_is_refused() {
        // Two tables of 4 bytes, each taking the same 8 bytes as stored as
        // they are: `wuff` would copy those 8 bytes for each, however many
        // tables there were.
        let mut forged = Vec::new();
        forged.extend(b"wOFF\0\x01\0\0");
        forged.extend(92u32.to_be_bytes()); // length
        forged.extend(2u16.to_be_bytes()); // numTables
        forged.extend([0; 2]); // reserved
        forged.extend(44u32.to_be_bytes()); // totalSfntSize
        forged.extend([0; 24]); // versions, metadata, private data
        for tag in [b"cmap", b"glyf"] {
            forged.extend(tag);
            forged.extend(84u32.to_be_bytes()); // offset, the same block
            forged.extend(8u32.to_be_bytes()); // compLength
            forged.extend(4u32.to_be_bytes()); // origLength
            forged.extend([0; 4]); // origChecksum
        }
        forged.extend([0; 8]);
        assert_eq!(forged.len(), 92);
        let error = font_data(&forged).expect_err("refused");
        assert!(error.contains("larger compressed"), "{error}");
    }

    #[test]
    fn a_woff2_font_declaring_more_than_its_size_allows_is_refused() {
        // One `cmap` table declaring 4 GiB from a brotli stream of 4 bytes
        // (`wuff` holds what a WOFF2 file decompresses to at most 100 times
        // the file's size, and 128 MiB).
        let mut forged = Vec::new();
        forged.extend(b"wOF2\0\x01\0\0");
        forged.extend(60u32.to_be_bytes()); // length
        forged.extend(1u16.to_be_bytes()); // numTables
        forged.extend([0; 2]); // reserved
        forged.extend(u32::MAX.to_be_bytes()); // totalSfntSize
        forged.extend(4u32.to_be_bytes()); // totalCompressedSize
        forged.extend([0; 24]); // versions, metadata, private data
        forged.push(0); // cmap, untransformed
        forged.extend([0x8f, 0xff, 0xff, 0xff, 0x7f]); // origLength, UIntBase128
        forged.extend([0; 6]); // the stream, padded to 4 bytes
        assert_eq!(forged.len(), 60);
        assert!(font_data(&forged).is_err());
    }

    #[test]
    fn em_font_size_is_of_the_inherited_size() {
        let parent = ResolvedTextStyle {
            font_size: px(16.0),
            ..ResolvedTextStyle::default()
        };
        let span = TextStyle {
            font_size_em: Some(0.875),
            letter_spacing_em: Some(0.1),
            ..TextStyle::default()
        };
        let r = parent.inherit(&span);
        assert_eq!(r.font_size, px(14.0));
        // Other ems follow the resolved size.
        assert!((r.letter_spacing.0 - 1.4).abs() < 1e-4);
    }
}

/// The engine calls a [`TextGeometry`] needs, object-safe.
pub(crate) trait GeometryEngine {
    fn geometry_lines(&self, layout: &TextLayout) -> Vec<TextLine>;
    fn geometry_hit_test(&self, layout: &TextLayout, point: Point<Points>) -> TextPosition;
    fn geometry_caret_rect(
        &self,
        layout: &TextLayout,
        position: TextPosition,
    ) -> Option<Bounds<Points>>;
    fn geometry_range_rects(
        &self,
        layout: &TextLayout,
        range: Range<u32>,
        out: &mut Vec<Bounds<Points>>,
    );
}

impl<M: TextEngine> GeometryEngine for M {
    fn geometry_lines(&self, layout: &TextLayout) -> Vec<TextLine> {
        self.lines(layout)
    }
    fn geometry_hit_test(&self, layout: &TextLayout, point: Point<Points>) -> TextPosition {
        self.hit_test(layout, point)
    }
    fn geometry_caret_rect(
        &self,
        layout: &TextLayout,
        position: TextPosition,
    ) -> Option<Bounds<Points>> {
        self.caret_rect(layout, position)
    }
    fn geometry_range_rects(
        &self,
        layout: &TextLayout,
        range: Range<u32>,
        out: &mut Vec<Bounds<Points>>,
    ) {
        self.range_rects(layout, range, out);
    }
}

/// A text block's final layout as the platform engine made it
/// ([`crate::Text::on_text_layout`]), to ask where its characters are:
/// the engine's own answers, not an estimate from the lines.
///
/// Offsets are UTF-16 units in the block's own text: the empty
/// placeholders the core adds for a span's padding are not counted, so
/// they match the text the app gave. Boxes are in the content box (y
/// down, points). Rust-only: it holds the engine and lives on the engine
/// thread.
#[derive(Clone)]
pub struct TextGeometry {
    engine: std::rc::Rc<dyn GeometryEngine>,
    layout: TextLayout,
    text: Arc<AttributedText>,
    /// The laid-out text's offsets of the padding placeholders, in order.
    spacers: Arc<[u32]>,
}

impl TextGeometry {
    pub(crate) fn new(
        engine: std::rc::Rc<dyn GeometryEngine>,
        layout: TextLayout,
        text: Arc<AttributedText>,
        spacers: &[u32],
    ) -> Self {
        let mut spacers = spacers.to_vec();
        spacers.sort_unstable();
        spacers.dedup();
        Self {
            engine,
            layout,
            text,
            spacers: spacers.into(),
        }
    }

    /// The offset in the app's text of laid-out offset `t`.
    fn to_source(&self, t: u32) -> u32 {
        t - self.spacers.partition_point(|&s| s < t) as u32
    }

    /// The laid-out offset of offset `s` in the app's text: past the
    /// placeholders before it, and past those at it unless `upstream`
    /// (the caret stays with the character before).
    fn to_laid(&self, s: u32, upstream: bool) -> u32 {
        let mut t = s;
        for &at in self.spacers.iter() {
            if at < t || (at == t && !upstream) {
                t += 1;
            } else {
                break;
            }
        }
        t
    }

    /// Its lines, in order, with their characters.
    pub fn lines(&self) -> Vec<TextLine> {
        let units: Vec<u16> = self.text.text.encode_utf16().collect();
        let mut lines = self.engine.geometry_lines(&self.layout);
        for line in &mut lines {
            let (start, end) = (line.start as usize, (line.end as usize).min(units.len()));
            if start < end {
                let mut text = String::from_utf16_lossy(&units[start..end]);
                if self
                    .spacers
                    .iter()
                    .any(|&s| s >= line.start && s < line.end)
                {
                    // Placeholders are one unit each: drop those at spacer
                    // offsets.
                    let mut k = line.start;
                    text = text
                        .chars()
                        .filter(|c| {
                            let at = k;
                            k += c.len_utf16() as u32;
                            !((*c == ATTACHMENT_CHAR || *c == PADDING_GLUE)
                                && self.spacers.binary_search(&at).is_ok())
                        })
                        .collect();
                }
                line.text = text;
            }
            line.start = self.to_source(line.start);
            line.end = self.to_source(line.end);
        }
        lines
    }

    /// The caret edges of line `index` and what ends it. Takes the lines
    /// returned by [`Self::lines`] so repeated queries need no new layout
    /// or allocation. Trailing spaces before the break stay in the line
    /// (callers strip them on soft wraps if needed). Returns `None` only
    /// when `index` is out of bounds; inconsistent ranges fall back to
    /// `line.start..line.end`.
    #[doc(hidden)]
    pub fn line_boundary(lines: &[TextLine], index: usize) -> Option<TextLineBoundary> {
        let line = lines.get(index)?;
        let next = lines.get(index + 1);
        let included = if line.text.ends_with("\r\n") {
            2
        } else {
            u32::from(line.text.ends_with(TextLineBreak::is_mandatory))
        };
        let after = next.map_or(line.end, |n| n.start);
        let fallback = || (line.end.max(line.start), TextLineBreak::End);
        let (end, kind) = match line.end.checked_sub(included) {
            Some(end) if end >= line.start && after >= line.end => match (after - end, next) {
                (0, None) => (end, TextLineBreak::End),
                (0, Some(_)) => (end, TextLineBreak::Soft),
                (n @ 1..=2, _) => (end, TextLineBreak::Hard(n)),
                _ => fallback(),
            },
            _ => fallback(),
        };
        let affinity = if end == line.start {
            Affinity::Downstream
        } else {
            Affinity::Upstream
        };
        Some(TextLineBoundary {
            start: TextPosition::new(line.start, Affinity::Downstream),
            end: TextPosition::new(end, affinity),
            kind,
        })
    }

    /// The caret position nearest `point` (content box).
    pub fn hit_test(&self, point: Point<Points>) -> TextPosition {
        let p = self.engine.geometry_hit_test(&self.layout, point);
        TextPosition::new(self.to_source(p.offset), p.affinity)
    }

    /// The caret at `position`: a box of no width as high as its line.
    pub fn caret_rect(&self, position: TextPosition) -> Option<Bounds<Points>> {
        let upstream = position.affinity == Affinity::Upstream;
        let t = self.to_laid(position.offset, upstream);
        self.engine
            .geometry_caret_rect(&self.layout, TextPosition::new(t, position.affinity))
    }

    /// The boxes that cover the characters of `range`, line high.
    pub fn range_rects(&self, range: Range<u32>) -> Vec<Bounds<Points>> {
        let mut out = Vec::new();
        if range.start < range.end {
            let r = self.to_laid(range.start, false)..self.to_laid(range.end, true);
            self.engine.geometry_range_rects(&self.layout, r, &mut out);
        }
        out
    }
}

crate::pooled_thread_local! {
    static GEOMETRY: std::cell::RefCell<Option<TextGeometry>> =
        const { std::cell::RefCell::new(None) };
}

/// The geometry of the text block whose `TextLayout` event is being
/// dispatched, for [`crate::Text::on_text_layout`]: the event's payload
/// crosses threads, the engine does not.
pub(crate) struct GeometryScope(Option<TextGeometry>);

impl GeometryScope {
    pub(crate) fn enter(geometry: TextGeometry) -> Self {
        Self(GEOMETRY.with(|g| g.replace(Some(geometry))))
    }

    /// The geometry of the event being dispatched, if any.
    pub(crate) fn current() -> Option<TextGeometry> {
        GEOMETRY.with(|g| g.borrow().clone())
    }
}

impl Drop for GeometryScope {
    fn drop(&mut self) {
        let previous = self.0.take();
        GEOMETRY.with(|g| *g.borrow_mut() = previous);
    }
}

impl fmt::Debug for TextGeometry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextGeometry")
            .field("spacers", &self.spacers)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod geometry_tests {
    use super::*;

    /// "a[pad]bc[pad]d": a padded span's placeholders, as the core adds them.
    fn padded() -> Arc<AttributedText> {
        let mut text = AttributedText {
            text: format!("a{ATTACHMENT_CHAR}bc{ATTACHMENT_CHAR}d"),
            ..AttributedText::default()
        };
        for index in [1, 4] {
            text.attachments.push(TextAttachment {
                index,
                width: Points(4.0),
                height: Points::ZERO,
            });
        }
        Arc::new(text)
    }

    fn geometry() -> TextGeometry {
        let engine = ApproxTextEngine;
        let text = padded();
        let prepared = engine.prepare(&text);
        let layout = engine.layout(&prepared, size(Points(1000.0), Points(100.0)));
        TextGeometry::new(std::rc::Rc::new(ApproxTextEngine), layout, text, &[1, 4])
    }

    #[test]
    fn padding_placeholders_are_not_offsets() {
        let g = geometry();
        let lines = g.lines();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "abcd");
        assert_eq!((lines[0].start, lines[0].end), (0, 4));
        let at = |o| {
            g.caret_rect(TextPosition::new(o, Affinity::Downstream))
                .unwrap()
                .origin
                .x
        };
        let laid = |o: u32| {
            ApproxTextEngine
                .caret_rect(&g.layout, TextPosition::new(o, Affinity::Downstream))
                .unwrap()
                .origin
                .x
        };
        // "b" is after the first placeholder, "d" after both.
        assert_eq!(at(1), laid(2));
        assert_eq!(at(3), laid(5));
        // And back: a point at "d" is offset 3 of the text.
        let p = point(laid(5), Points(1.0));
        assert_eq!(g.hit_test(p).offset, 3);
        // A range over "bc" covers the laid-out "bc", not the spacers.
        let r = g.range_rects(1..3);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].origin.x, laid(2));
    }

    #[test]
    fn zero_height_user_attachments_stay_in_source_offsets() {
        let engine = ApproxTextEngine;
        let mut text = AttributedText {
            text: format!("a{ATTACHMENT_CHAR}b"),
            ..AttributedText::default()
        };
        text.attachments.push(TextAttachment {
            index: 1,
            width: Points(40.0),
            height: Points::ZERO,
        });
        let text = Arc::new(text);
        let prepared = engine.prepare(&text);
        let layout = engine.layout(&prepared, size(Points(1000.0), Points(100.0)));
        // Not a synthetic span-padding spacer, so its offset remains part of the source text.
        let g = TextGeometry::new(std::rc::Rc::new(ApproxTextEngine), layout, text, &[]);
        let lines = g.lines();
        assert_eq!(lines.len(), 1);
        assert_eq!((lines[0].start, lines[0].end), (0, 3));
        assert_eq!(lines[0].text, format!("a{ATTACHMENT_CHAR}b"));
        let r = g.range_rects(1..2);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].size.width, Points(40.0));
    }

    #[test]
    fn approx_engine_hit_test_and_range_rects_respect_attachment_widths() {
        let engine = ApproxTextEngine;
        let style = ResolvedTextStyle {
            font_size: px(10.0 / 0.55),
            ..ResolvedTextStyle::default()
        };
        let mut t = AttributedText::default();
        t.push("ab", style);
        t.push_attachment(size(px(80.0), px(16.0)), style);
        t.push("cd", style);
        let prepared = engine.prepare(&t);
        let layout = engine.layout(&prepared, size(px(300.0), px(20.0)));

        let x = |o| {
            engine
                .caret_rect(&layout, TextPosition::new(o, Affinity::Downstream))
                .map(|b| b.origin.x.0.round())
        };
        assert_eq!(x(0), Some(0.0));
        assert_eq!(x(2), Some(20.0));
        assert_eq!(x(3), Some(100.0));
        assert_eq!(x(5), Some(120.0));

        let mut rects = Vec::new();
        engine.range_rects(&layout, 2..3, &mut rects);
        assert_eq!(rects.len(), 1);
        assert_eq!(rects[0].origin.x.0.round(), 20.0);
        assert_eq!(rects[0].size.width.0.round(), 80.0);

        assert_eq!(engine.hit_test(&layout, point(px(19.0), px(5.0))).offset, 2);
        assert_eq!(engine.hit_test(&layout, point(px(50.0), px(5.0))).offset, 2);
        assert_eq!(engine.hit_test(&layout, point(px(70.0), px(5.0))).offset, 3);
        assert_eq!(
            engine.hit_test(&layout, point(px(101.0), px(5.0))).offset,
            3
        );
        assert_eq!(
            engine.hit_test(&layout, point(px(118.0), px(5.0))).offset,
            5
        );
    }
}
