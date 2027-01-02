use std::{
    ptr::NonNull,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

use nsh_core::{
    AttributedText, BackgroundBox, FamilyName, LinePiece, Points, ResolvedTextStyle, TextAlign,
};
use objc2_core_foundation::{
    CFArray, CFAttributedString, CFDictionary, CFIndex, CFMutableAttributedString, CFNumber,
    CFRange, CFRetained, CFString, CFType, CGAffineTransform, CGFloat, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{CGColor, CGContext, CGLineCap, CGPath};
use objc2_core_text::{
    CTFont, CTFontDescriptor, CTFontSymbolicTraits, CTFontUIFontType, CTFrame, CTFramesetter,
    CTLine, CTRun, CTRunStatus, kCTFontAttributeName, kCTFontTraitsAttribute, kCTFontWeightTrait,
    kCTKernAttributeName, kCTLanguageAttributeName, kCTRunDelegateAttributeName,
};

struct CFStringKey(CFRetained<CFString>);
// SAFETY: CFStrings are immutable and thread-safe.
unsafe impl Send for CFStringKey {}
// SAFETY: as above.
unsafe impl Sync for CFStringKey {}

struct SetKey(CFRetained<objc2_core_foundation::CFCharacterSet>);
// SAFETY: immutable CFCharacterSet is thread-safe like CFString.
unsafe impl Send for SetKey {}
// SAFETY: as above.
unsafe impl Sync for SetKey {}

fn hard_break_set() -> &'static CFRetained<objc2_core_foundation::CFCharacterSet> {
    static SET: OnceLock<SetKey> = OnceLock::new();
    let s = SET.get_or_init(|| {
        let chars = CFString::from_static_str("\n\r\u{b}\u{c}\u{85}\u{2028}\u{2029}");
        // SAFETY: static allocator and valid string of the 7 break chars.
        let set = unsafe {
            objc2_core_foundation::CFCharacterSet::with_characters_in_string(None, Some(&chars))
        }
        .expect("mandatory break character set");
        SetKey(set)
    });
    &s.0
}

/// The characters of Unicode's mark categories, which draw on the character
/// before them.
fn mark_set() -> &'static CFRetained<objc2_core_foundation::CFCharacterSet> {
    use objc2_core_foundation::{CFCharacterSet, CFCharacterSetPredefinedSet};

    static SET: OnceLock<SetKey> = OnceLock::new();
    &SET.get_or_init(|| {
        let set = CFCharacterSet::predefined(CFCharacterSetPredefinedSet::NonBase);
        SetKey(set.expect("the system's set of marks"))
    })
    .0
}

fn static_key(slot: &'static OnceLock<CFStringKey>, name: &'static str) -> &'static CFString {
    &slot
        .get_or_init(|| CFStringKey(CFString::from_static_str(name)))
        .0
}

/// Attribute marking struck through characters: drawn by the platform in the
/// text's decoration color.
pub fn strikethrough_key() -> &'static CFString {
    static KEY: OnceLock<CFStringKey> = OnceLock::new();
    static_key(&KEY, "NshStrikethroughColor")
}

/// Attribute marking underlined characters whose line CoreText cannot draw
/// (styled, thick or offset).
pub fn underline_key() -> &'static CFString {
    static KEY: OnceLock<CFStringKey> = OnceLock::new();
    static_key(&KEY, "NshUnderlineColor")
}

/// Attribute carrying how drawn decoration lines look: a `CFArray` of
/// [style, thickness (0: the font's), offset (NaN: the font's)].
pub fn decoration_key() -> &'static CFString {
    static KEY: OnceLock<CFStringKey> = OnceLock::new();
    static_key(&KEY, "NshDecorationStyle")
}

/// Attribute marking the characters of a span background (the node that set it,
/// a `CFNumber`).
pub fn background_key() -> &'static CFString {
    static KEY: OnceLock<CFStringKey> = OnceLock::new();
    static_key(&KEY, "NshBackground")
}

/// Attribute marking the ellipsis token of a truncated line (a `CFNumber`):
/// its run claims the characters it cut, which are not on screen to select.
pub fn ellipsis_key() -> &'static CFString {
    static KEY: OnceLock<CFStringKey> = OnceLock::new();
    static_key(&KEY, "NshEllipsis")
}

/// Whether `run` is an inline attachment's placeholder delegate run.
///
/// # Safety
///
/// `run` must be a valid CoreText run belonging to a laid-out line.
pub unsafe fn is_attachment_run(run: &CTRun) -> bool {
    let key: *const CFString = unsafe { kCTRunDelegateAttributeName };
    // SAFETY: caller guarantees `run` is valid; `kCTRunDelegateAttributeName` is
    // an immutable CoreText key.
    unsafe { run.attributes().contains_ptr_key(key.cast()) }
}

/// The angle synthesized italics lean by: CSS's for `oblique` (14°), the
/// slant browsers and Android give italic text in a font without an
/// italic face.
const OBLIQUE_ANGLE: CGFloat = 14.0;

/// `font` leaning by [`OBLIQUE_ANGLE`]: a shear in its matrix, which
/// `CTLineDraw` draws its glyphs with, their advances unchanged
/// (`CTRunDraw` draws in the context's text matrix: set the run's,
/// `CTRunGetTextMatrix`, first).
pub fn oblique(font: &CTFont) -> CFRetained<CTFont> {
    let skew = CGAffineTransform {
        a: 1.0,
        b: 0.0,
        c: OBLIQUE_ANGLE.to_radians().tan(),
        d: 1.0,
        tx: 0.0,
        ty: 0.0,
    };
    // SAFETY: a valid font; size 0 keeps its size; a live matrix.
    unsafe { font.copy_with_attributes(0.0, &skew, None) }
}

/// CoreText's own `kind` of system font at `weight` (an `NSFontWeight` /
/// `UIFontWeight`), for when AppKit or UIKit answers no font (#8422):
/// rarely, as an app starts, for a reason not known. `None` when CoreText
/// has none either.
#[cold]
pub fn fallback_ui_font(
    kind: CTFontUIFontType,
    size: CGFloat,
    weight: CGFloat,
) -> Option<CFRetained<CTFont>> {
    log::warn!("the system gave no font (size {size}, weight {weight}); asking CoreText for one");
    // SAFETY: a plain constructor; no language is the system's.
    let font = unsafe { CTFont::new_ui_font_for_language(kind, size, None) }?;
    let weight = CFNumber::new_cgfloat(weight);
    // SAFETY: immutable CoreText constants.
    let (traits, weight_trait) = unsafe { (kCTFontTraitsAttribute, kCTFontWeightTrait) };
    let weight = CFDictionary::<CFString, CFType>::from_slices(&[weight_trait], &[weight.as_ref()]);
    let attributes = CFDictionary::<CFString, CFType>::from_slices(&[traits], &[weight.as_ref()]);
    // SAFETY: the attribute's value has the type CoreText documents; size 0
    // and a null matrix keep the font's.
    Some(unsafe {
        let descriptor = CTFontDescriptor::with_attributes(attributes.as_opaque());
        font.copy_with_attributes(0.0, std::ptr::null(), Some(&descriptor))
    })
}

/// [`fallback_ui_font`] of the system font. Text needs some font: Helvetica when
/// CoreText has no system font, since it answers a name with a font always.
#[cold]
pub fn fallback_system_font(size: CGFloat, weight: CGFloat) -> CFRetained<CTFont> {
    fallback_ui_font(CTFontUIFontType::System, size, weight).unwrap_or_else(|| {
        // SAFETY: a plain constructor; a null matrix is the identity.
        unsafe {
            CTFont::with_name(
                &CFString::from_static_str("Helvetica"),
                size,
                std::ptr::null(),
            )
        }
    })
}

/// Apply the style to a face selected from `family`. System UI faces already
/// have the platform's calibrated weight at the nine standard CSS weights;
/// copying their variation descriptor can lose the UI metrics of CJK fallback
/// fonts. Named faces and intermediate weights still use the exact `wght` axis.
pub fn styled_face(
    font: CFRetained<CTFont>,
    family: FamilyName<'_>,
    style: &ResolvedTextStyle,
    fallback: bool,
) -> CFRetained<CTFont> {
    let mut font = if style.italic {
        // A cascade list ignores a font's shear: keep a fallback without an
        // italic face upright here; slant_fallbacks leans its typeset runs.
        if fallback {
            italic_face(&font).unwrap_or(font)
        } else {
            italic(&font)
        }
    } else {
        font
    };
    // Standard CSS weights on generic families keep the platform UI face; see `docs/dev/pitfalls.md`.
    if matches!(family, FamilyName::Named(_))
        || !matches!(
            style.font_weight,
            100 | 200 | 300 | 400 | 500 | 600 | 700 | 800 | 900
        )
    {
        with_axes(&mut font, &[(*b"wght", f32::from(style.font_weight))]);
    }
    // After the weight: a `wght` among them wins, as in CSS.
    with_axes(&mut font, style.font_variation_settings.axes());
    font
}

/// Set axes of a variable face, each within its range; the others keep their
/// values, and an axis the face lacks is ignored. A static face retains the
/// platform's trait-based matching.
fn with_axes(font: &mut CFRetained<CTFont>, wanted: &[([u8; 4], f32)]) {
    use objc2_core_text::{
        kCTFontVariationAttribute, kCTFontVariationAxisIdentifierKey,
        kCTFontVariationAxisMaximumValueKey, kCTFontVariationAxisMinimumValueKey,
    };
    if wanted.is_empty() {
        return;
    }
    // SAFETY: CoreText returns an array of axis dictionaries with string
    // keys and numeric identifiers and bounds. The descriptor has only the
    // specified axes; size and matrix remain those of the font.
    unsafe {
        let Some(axes) = font.variation_axes() else {
            return;
        };
        let axes: &objc2_core_foundation::CFArray<CFDictionary<CFString, CFType>> =
            axes.cast_unchecked();
        let mut set = Vec::new();
        for axis in axes.iter() {
            let number = |key: &CFString| axis.get(key)?.downcast::<CFNumber>().ok();
            let Some(id) = number(kCTFontVariationAxisIdentifierKey) else {
                continue;
            };
            let Some(&(_, value)) = wanted
                .iter()
                .find(|(tag, _)| id.as_i32() == Some(i32::from_be_bytes(*tag)))
            else {
                continue;
            };
            let bound = |key| number(key).and_then(|n| n.as_cgfloat());
            let (Some(min), Some(max)) = (
                bound(kCTFontVariationAxisMinimumValueKey),
                bound(kCTFontVariationAxisMaximumValueKey),
            ) else {
                continue;
            };
            let value = CFNumber::new_cgfloat(CGFloat::from(value).clamp(min, max));
            set.push((id, value));
        }
        if set.is_empty() {
            return;
        }
        let (ids, values): (Vec<&CFNumber>, Vec<&CFNumber>) =
            set.iter().map(|(id, value)| (&**id, &**value)).unzip();
        let variation = CFDictionary::from_slices(&ids, &values);
        let attributes = CFDictionary::<CFString, CFType>::from_slices(
            &[kCTFontVariationAttribute],
            &[variation.as_ref()],
        );
        // Not a copy of the font's own descriptor: with a system font's,
        // CoreText puts `opsz` back to the one of the font's size.
        let descriptor = CTFontDescriptor::with_attributes(attributes.as_opaque());
        *font = font.copy_with_attributes(0.0, std::ptr::null(), Some(&descriptor));
    }
}

/// The italic face of `font`'s family, if it has one.
pub fn italic_face(font: &CTFont) -> Option<CFRetained<CTFont>> {
    let italic = CTFontSymbolicTraits::TraitItalic;
    // SAFETY: a valid font; size 0 and a null matrix keep its own.
    unsafe { font.copy_with_symbolic_traits(0.0, std::ptr::null(), italic, italic) }
}

/// The font of italic text in `font`: its italic face, or `font` leaning
/// ([`oblique`]) where its family has none (CJK fonts, a family shipped
/// without italics), as CSS synthesizes one (`font-synthesis: style`).
pub fn italic(font: &CTFont) -> CFRetained<CTFont> {
    italic_face(font).unwrap_or_else(|| oblique(font))
}

/// Whether text in `font` comes out slanted: an italic face, or a shear in
/// its matrix.
fn slanted(font: &CTFont) -> bool {
    // SAFETY: a valid font.
    unsafe {
        font.symbolic_traits()
            .contains(CTFontSymbolicTraits::TraitItalic)
            || font.matrix().c != 0.0
    }
}

/// Whether `font` has a glyph for every character of `range` in `text`
/// (CoreText maps line breaks and tabs in every font).
fn covers(font: &CTFont, text: &CFString, range: CFRange) -> bool {
    let len = match usize::try_from(range.length) {
        Ok(len) if len > 0 => len,
        _ => return true,
    };
    let mut chars = vec![0_u16; len];
    let mut glyphs = vec![0_u16; len];
    // SAFETY: `range` lies within the string; both buffers hold its length.
    unsafe {
        text.characters(range, chars.as_mut_ptr());
        font.glyphs_for_characters(
            NonNull::from(&mut chars[..]).cast(),
            NonNull::from(&mut glyphs[..]).cast(),
            range.length,
        )
    }
}

/// Slants the characters of `range` in `string` that CoreText takes from
/// another font than `font`, the range's italic font ([`italic`]), where
/// that font has no italic face: CJK text in the system font's italic,
/// whose fallback fonts are upright, and a family list's fallbacks without
/// one, upright in its cascade list (CoreText ignores a matrix there). Each
/// such run gets its font leaning ([`oblique`]). Text `font` has every
/// character of costs one lookup of its glyphs; call it for italic text
/// only.
pub fn slant_fallbacks(string: &CFMutableAttributedString, range: CFRange, font: &CTFont) {
    let attributed: &CFAttributedString = string;
    let Some(text) = attributed.string() else {
        return;
    };
    if covers(font, &text, range) {
        return;
    }
    // The fonts CoreText typesets the range in: its runs' fonts.
    // SAFETY: a valid string and a range within it.
    let Some(part) = (unsafe { CFAttributedString::with_substring(None, Some(attributed), range) })
    else {
        return;
    };
    // SAFETY: a valid attributed string; the line's own run array (of
    // CTRuns) and attribute dictionaries, whose font values are CTFonts;
    // ranges within the string.
    unsafe {
        let line = CTLine::with_attributed_string(&part);
        let runs = line.glyph_runs();
        for i in 0..runs.count() {
            let run = &*runs.value_at_index(i).cast::<CTRun>();
            let attributes = run.attributes();
            let attributes: &CFDictionary<CFString, CFType> = attributes.cast_unchecked();
            let Some(fallback) = attributes
                .get(kCTFontAttributeName)
                .and_then(|f| f.downcast::<CTFont>().ok())
            else {
                continue;
            };
            if slanted(&fallback) {
                continue;
            }
            let at = run.string_range();
            CFMutableAttributedString::set_attribute(
                Some(string),
                CFRange {
                    location: range.location + at.location,
                    length: at.length,
                },
                Some(kCTFontAttributeName),
                Some(oblique(&fallback).as_ref()),
            );
        }
    }
}

/// The space before the glyphs of the run at `index` of a line's `runs`,
/// given the x of its first glyph, `first`, and its `width`: [`space_after`]
/// the run before it.
///
/// # Safety
///
/// `runs` must be a line's runs, and `index` one of them that has a glyph.
pub unsafe fn space_before_run(
    runs: &CFArray,
    index: CFIndex,
    first: CGFloat,
    width: CGFloat,
) -> CGFloat {
    // SAFETY: the caller guarantees `index` and those before it.
    let run = |i| unsafe { &*runs.value_at_index(i).cast::<CTRun>() };
    let before = (0..index)
        .rev()
        .map(run)
        // SAFETY: a valid run.
        .find(|run| unsafe { run.glyph_count() } > 0)
        .map(|run| {
            let (first, width) = run_place(run);
            (run, first + width)
        });
    // SAFETY: runs of one line, which have glyphs.
    unsafe { space_after(before, run(index), first, width) }
}

/// The space before the glyphs of `run`, in a line where the last run
/// `before` it that has a glyph (`None`: no such run) ends at the x it comes
/// with.
///
/// The space CoreText adds after a CJK character, before a Latin one, comes
/// before the glyphs of the Latin run: the run's width has the space, and its
/// first glyph stands after it. So the run starts that much before its first
/// glyph, where the caret stands, and ends its width after that. The same
/// goes for what CoreText takes from a fullwidth bracket. The space before a
/// CJK character is part of the last Latin glyph's advance.
///
/// The caller has the x of the run's first glyph, `first`, and the run's
/// `width`.
///
/// # Safety
///
/// The runs must be of one line and have a glyph.
unsafe fn space_after(
    before: Option<(&CTRun, CGFloat)>,
    run: &CTRun,
    first: CGFloat,
    width: CGFloat,
) -> CGFloat {
    // Most runs start where the one before ends, with no space. Only the
    // others are asked for it, which costs far more than places.
    if same_place(first, before.map_or(0.0, |(_, end)| end)) {
        return 0.0;
    }
    let mut origin = CGPoint::ZERO;
    let one = CFRange {
        location: 0,
        length: 1,
    };
    // SAFETY: a valid run, whose first glyph's origin goes to a buffer of
    // one; no advances wanted, for which null is allowed.
    unsafe { run.base_advances_and_origins(one, std::ptr::null_mut(), &mut origin) };
    if same_place(origin.x, 0.0) {
        // Some right-to-left runs have a space all the same.
        return space_beside_glyphs(before.map(|(run, _)| run), run, first, width);
    }
    origin.x
}

/// [`space_after`] for a run that has a glyph and whose first one has no
/// origin of its own: what the run is wider than its glyphs, where that is
/// before them.
fn space_beside_glyphs(
    before: Option<&CTRun>,
    run: &CTRun,
    first: CGFloat,
    width: CGFloat,
) -> CGFloat {
    // SAFETY: a valid run.
    let mut advances = vec![CGSize::ZERO; unsafe { run.glyph_count() } as usize];
    let buffer = NonNull::new(advances.as_mut_ptr()).expect("a buffer");
    // SAFETY: a buffer of one advance per glyph.
    unsafe { run.advances(WHOLE_RUN, buffer) };
    let space = width - advances.iter().map(|a| a.width).sum::<CGFloat>();
    if same_place(space, 0.0) {
        return 0.0;
    }
    // It is before the glyphs where the last one ends that much short.
    // Elsewhere, as in a justified Thai or Devanagari run, it is between
    // them.
    let end = last_glyph(run) + advances.last().map_or(0.0, |a| a.width);
    if (first + width - space - end).abs() >= 0.001 {
        return 0.0;
    }
    // Nor does the width of a justified run say anything that starts at the
    // last glyph of a run with a space before its own.
    if before.is_some_and(|run| same_place(first, last_glyph(run) + last_advance(run))) {
        return 0.0;
    }
    space
}

/// Whether two places in a line (points) are one. CoreText adds up both, so
/// they differ by rounding alone, less than a billionth of a point in a line
/// of 100,000; the least space it adds, an eighth of an em, is a thousandth
/// of a point only for a font size of 0.008. Between the two, taking either
/// answer moves an edge by less than this.
fn same_place(a: CGFloat, b: CGFloat) -> bool {
    (a - b).abs() < 1e-6
}

/// Calls `f` with the boxes behind the spans of `text` that have a
/// background, and the y of the origin of the line each is on: per line of
/// `lines`, which come with their origins, its runs (CoreText splits them
/// where a background starts or ends) joined by [`BackgroundBox::join`], as
/// tall as their fonts.
pub fn background_boxes<'a>(
    text: &AttributedText,
    lines: impl IntoIterator<Item = (&'a CTLine, CGPoint)>,
    mut f: impl FnMut(CGFloat, BackgroundBox),
) {
    let mut pieces = Vec::new();
    for (line, origin) in lines {
        pieces.clear();
        place_runs(text, line, origin.x, &mut pieces);
        if !pieces.is_sorted_by(|a, b| a.x <= b.x) {
            pieces.sort_by(|a, b| a.x.0.total_cmp(&b.x.0));
        }
        // Whitespace hanging past the line's end: on its left right to left.
        let null = std::ptr::null_mut;
        // SAFETY: a valid line, and null out pointers, which are allowed.
        let (width, trailing) = unsafe {
            (
                line.typographic_bounds(null(), null(), null()),
                line.trailing_whitespace_width(),
            )
        };
        let x = origin.x as f32;
        let (left, right) = if text.rtl {
            (x + trailing as f32, x + width as f32)
        } else {
            (x, x + (width - trailing) as f32)
        };
        let pieces = pieces.iter().copied();
        BackgroundBox::join(pieces, (Points(left), Points(right)), |b| f(origin.y, b));
    }
}

/// Adds the runs of `line` that have a glyph to `pieces`, the line's origin
/// at `x`, each from the space before its glyphs on.
///
/// A run after one left to right starts where that ends, so the space is how
/// far its first glyph stands from there. [`space_after`] asks CoreText for it,
/// which costs far more, but only for the first run of a line and for one after
/// a run right to left: where a run stands at the end of the one before, but
/// for rounding, it tells so without asking.
fn place_runs(text: &AttributedText, line: &CTLine, x: CGFloat, pieces: &mut Vec<LinePiece>) {
    let mut before: Option<(&CTRun, CGFloat)> = None;
    // Whether the last run is right to left.
    let mut rtl = false;
    // SAFETY: the line's own run array (of CTRuns), which the line keeps.
    let all = unsafe { line.glyph_runs() };
    for i in 0..all.count() {
        let (mut ascent, mut descent) = (0.0, 0.0);
        // SAFETY: an index within the array, valid or null out pointers and,
        // past the check, a run that has a glyph, after another of its line.
        let (first, width, space, index) = unsafe {
            let run = &*all.value_at_index(i).cast::<CTRun>();
            if run.glyph_count() == 0 {
                continue;
            }
            let first = first_position(run);
            let null = std::ptr::null_mut();
            let width = run.typographic_bounds(WHOLE_RUN, &mut ascent, &mut descent, null);
            let space = match before {
                Some((_, end)) if !rtl && !same_place(first.x, end) => first.x - end,
                _ => space_after(before, run, first.x, width),
            };
            rtl = run.status().contains(CTRunStatus::RightToLeft);
            before = Some((run, first.x - space + width));
            (
                first,
                width,
                space,
                run.string_range().location.max(0) as u32,
            )
        };
        // An attachment's placeholder is as tall as it: the text around it
        // sets the box.
        if text.attachments.iter().any(|a| a.index == index) {
            (ascent, descent) = (0.0, 0.0);
        } else {
            // A shifted run's glyphs (`kCTBaselineOffsetAttributeName`)
            // stand above the baseline by their position: its box goes with
            // them.
            (ascent, descent) = (ascent + first.y, descent - first.y);
        }
        pieces.push(LinePiece {
            x: Points((x + first.x - space) as f32),
            width: Points(width as f32),
            background: text.background_at(index),
            ascent: Points(ascent as f32),
            descent: Points(descent as f32),
        });
    }
}

/// CoreText's range for every glyph of a run.
const WHOLE_RUN: CFRange = CFRange {
    location: 0,
    length: 0,
};

/// The x of the first glyph of `run`, which has one, and the run's width.
fn run_place(run: &CTRun) -> (CGFloat, CGFloat) {
    let mut first = CGPoint::ZERO;
    let one = CFRange {
        location: 0,
        length: 1,
    };
    let null = std::ptr::null_mut;
    // SAFETY: a valid run, one position, and null out pointers, which are
    // allowed.
    unsafe {
        run.positions(one, NonNull::from(&mut first));
        (
            first.x,
            run.typographic_bounds(WHOLE_RUN, null(), null(), null()),
        )
    }
}

/// Where the first glyph of `run` stands.
///
/// # Safety
///
/// The run must have a glyph.
unsafe fn first_position(run: &CTRun) -> CGPoint {
    // SAFETY: a valid run, its own positions, and a glyph by this function's
    // contract.
    let mut first = unsafe { first_of(run, run.positions_ptr()) };
    // CoreText has it before the run's text matrix, whose shear ([`oblique`])
    // takes a raised glyph aside.
    if first.y != 0.0 {
        // SAFETY: a valid run.
        first.x += first.y * unsafe { run.text_matrix() }.c;
    }
    first
}

/// What CoreText has for the first glyph of `run`, read from its own array of
/// the run's positions, which costs less than a copy. CoreText may have none
/// to give (null).
///
/// # Safety
///
/// The run must have a glyph, and `positions` be null or what
/// `CTRunGetPositionsPtr` returned for it.
unsafe fn first_of(run: &CTRun, positions: *const CGPoint) -> CGPoint {
    // SAFETY: not null, it is an array with a position for each glyph, of
    // which there is one at least. It belongs to the run, which `run` keeps
    // alive and nothing changes, and the position is copied out of it here.
    if let Some(&first) = unsafe { positions.as_ref() } {
        return first;
    }
    let mut first = CGPoint::ZERO;
    let one = CFRange {
        location: 0,
        length: 1,
    };
    // SAFETY: a valid run with a glyph, whose position goes to a buffer of
    // one.
    unsafe { run.positions(one, NonNull::from(&mut first)) };
    first
}

/// CoreText's range for the last glyph of `run`, which has one.
fn last_of(run: &CTRun) -> CFRange {
    CFRange {
        // SAFETY: a valid run.
        location: unsafe { run.glyph_count() } - 1,
        length: 1,
    }
}

/// The x of the last glyph of `run`, which has one.
fn last_glyph(run: &CTRun) -> CGFloat {
    let mut at = CGPoint::ZERO;
    // SAFETY: a valid run, and its last glyph's position.
    unsafe { run.positions(last_of(run), NonNull::from(&mut at)) };
    at.x
}

/// The advance of the last glyph of `run`, which has one: with the space
/// after it, which its typographic width leaves out.
fn last_advance(run: &CTRun) -> CGFloat {
    let mut advance = CGSize::ZERO;
    // SAFETY: a valid run, and its last glyph's advance.
    unsafe { run.advances(last_of(run), NonNull::from(&mut advance)) };
    advance.width
}

/// The runs of a line, measured one after the other: each is told where the
/// one before it ends, which costs less than to measure that one again.
pub struct RunSpans<'a> {
    runs: &'a CFArray,
    /// The last run measured, and where it ends.
    last: Option<(CFIndex, &'a CTRun, CGFloat)>,
    positions: Vec<CGPoint>,
}

impl<'a> RunSpans<'a> {
    /// # Safety
    ///
    /// `runs` must be a line's runs.
    pub unsafe fn new(runs: &'a CFArray) -> Self {
        RunSpans {
            runs,
            last: None,
            positions: Vec::new(),
        }
    }

    /// What [`run_visual_span`] has for all of the run at `index`, from the
    /// space before it on, and that space ([`space_before_run`]).
    ///
    /// # Safety
    ///
    /// `index` must be that of a run.
    pub unsafe fn whole(&mut self, index: CFIndex) -> Option<(CGFloat, CGFloat, CGFloat)> {
        // SAFETY: as the caller guarantees; a run with a span has a glyph.
        unsafe {
            let run = &*self.runs.value_at_index(index).cast::<CTRun>();
            let (left, width) = run_visual_span(run, WHOLE_RUN, &mut self.positions)?;
            let first = self.positions[0].x;
            let space = match self.last {
                Some((at, before, end)) if at + 1 == index => {
                    space_after(Some((before, end)), run, first, width)
                }
                _ => space_before_run(self.runs, index, first, width),
            };
            self.last = Some((index, run, first - space + width));
            Some((left - space, width, space))
        }
    }
}

/// From where to where the characters `a..b` of `line` go, its origin at
/// `x`: from the caret before them to the one after. Only the runs they
/// start and end in are measured. `None` when the runs have to be taken one
/// by one: some run right to left or, in a line `cut` short, are an
/// ellipsis; or none of the characters is in the line.
///
/// Whether a run is an ellipsis is most of what looking at it takes, so
/// `cut` is worth telling.
pub fn left_to_right_extent(
    line: &CTLine,
    x: CGFloat,
    (a, b): (CFIndex, CFIndex),
    cut: bool,
) -> Option<(CGFloat, CGFloat)> {
    let key: *const CFString = ellipsis_key();
    let mut ends: Option<[(CFIndex, CFRange); 2]> = None;
    // SAFETY: the line's own run array (of CTRuns); an immutable key of ours.
    let runs = unsafe { line.glyph_runs() };
    for i in 0..runs.count() {
        // SAFETY: an index within the array, and a valid run.
        let range = unsafe {
            let run = &*runs.value_at_index(i).cast::<CTRun>();
            if run.glyph_count() <= 0 {
                continue;
            }
            if run.status().contains(CTRunStatus::RightToLeft)
                || cut && run.attributes().contains_ptr_key(key.cast())
            {
                return None;
            }
            run.string_range()
        };
        if a.max(range.location) < b.min(range.location + range.length) {
            ends = Some([ends.map_or((i, range), |[first, _]| first), (i, range)]);
        }
    }
    let [first, last] = ends?;
    let span = |(i, range): (CFIndex, CFRange)| {
        // SAFETY: a run of the line's, which has a glyph.
        let (place, space) = unsafe {
            let run = &*runs.value_at_index(i).cast::<CTRun>();
            let (first, width) = run_place(run);
            ((first, width), space_before_run(&runs, i, first, width))
        };
        let left = x + place.0 - space;
        // SAFETY: a valid line; no secondary offset wanted.
        let caret = |i| x + unsafe { line.offset_for_string_index(i, std::ptr::null_mut()) };
        // The run's own edges, not the offsets of the characters beyond it,
        // which belong to the next run.
        let from = if a <= range.location { left } else { caret(a) };
        let to = if b >= range.location + range.length {
            left + place.1
        } else {
            caret(b)
        };
        (from.min(to), from.max(to))
    };
    let (left, right) = span(first);
    if first.0 == last.0 {
        return Some((left, right));
    }
    // Both ends of both: the offset inside a character of several units, as
    // an emoji, can be left of the runs before it.
    let (last_left, last_right) = span(last);
    Some((left.min(last_left), right.max(last_right)))
}

/// Returns `(left, width)` relative to the line's origin for glyph `range` in
/// `run` (`range.length == 0` measures the whole run), reusing `positions`.
/// Returns `None` when the run has no glyphs or zero width.
///
/// # Safety
///
/// `run` must be a valid CoreText run and `range` (if non-empty) must lie
/// within `0..run.glyph_count()`.
pub unsafe fn run_visual_span(
    run: &CTRun,
    range: CFRange,
    positions: &mut Vec<CGPoint>,
) -> Option<(CGFloat, CGFloat)> {
    // SAFETY: caller guarantees `run` is valid.
    let count = unsafe { run.glyph_count() };
    let range = if range.length <= 0 {
        CFRange {
            location: 0,
            length: count,
        }
    } else {
        range
    };
    if range.length <= 0 || count <= 0 {
        return None;
    }
    let len = usize::try_from(range.length).ok()?;
    positions.clear();
    positions.resize(len, CGPoint::new(0.0, 0.0));
    let ptr = NonNull::new(positions.as_mut_ptr())?;
    // SAFETY: `positions` has `range.length` elements and `range` lies within `run`.
    unsafe { run.positions(range, ptr) };
    // In right-to-left runs, glyphs appear visually right-to-left while logical
    // indices and string-index offsets sit at the right edge; taking the
    // minimum glyph x gives the visual left edge in both LTR and RTL runs.
    let left = positions
        .iter()
        .map(|p| p.x)
        .fold(CGFloat::INFINITY, CGFloat::min);
    // SAFETY: null out pointers are documented optional by CoreText.
    let width = unsafe {
        run.typographic_bounds(
            range,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (width > 0.0 && left.is_finite()).then_some((left, width))
}

/// How far below the baseline the center of a solid underline of
/// `thickness` goes when no offset is set: where the browser puts it
/// (`nsh_core::TextDecoration::auto_underline`), not the font's own
/// position. Where glyphs cross it, the line breaks ([`ink_gaps`]).
pub fn underline_below(_font: &CTFont, thickness: CGFloat) -> CGFloat {
    let (top, thickness) = nsh_core::TextDecoration::auto_underline(0.0, Some(thickness as f32));
    CGFloat::from(top + thickness / 2.0)
}

/// The thickness of an underline in `font` without one of its own: a
/// sixteenth of the font's size, as the browser draws it
/// (`nsh_core::TextDecoration::auto_underline`).
pub fn underline_thickness(font: &CTFont) -> CGFloat {
    // SAFETY: a metric of a live font.
    let size = unsafe { font.size() } as f32;
    CGFloat::from(nsh_core::TextDecoration::auto_underline(size, None).1)
}

/// An underline of `style` from `x`, `width` long, centered on `y`, as
/// [`stroke_decoration`] draws it, but a solid one (style 0) is left out
/// where `line`'s glyphs cross it ([`ink_gaps`]), the line's origin at
/// `origin` in the same space.
#[allow(clippy::too_many_arguments)]
pub fn stroke_underline(
    cx: &CGContext,
    color: &CGColor,
    style: i32,
    (x, y, width, thickness): (CGFloat, CGFloat, CGFloat, CGFloat),
    whole: (CGFloat, CGFloat),
    line: &CTLine,
    origin: CGPoint,
) {
    if style != 0 {
        stroke_decoration(cx, color, style, x, y, width, thickness, whole);
        return;
    }
    // Glyphs are measured against the unsnapped line: the same band on
    // every line, so each glyph's crossing is measured once.
    let mut gaps = ink_gaps(line, origin.y - y, thickness);
    let (y, thickness) = snap_line(cx, y, thickness);
    let left = (x - origin.x) as f32;
    for (l, r) in nsh_core::SkipInk::pieces(left, left + width as f32, &mut gaps) {
        let l = origin.x + CGFloat::from(l);
        stroke_decoration(
            cx,
            color,
            0,
            l,
            y,
            origin.x + CGFloat::from(r) - l,
            thickness,
            whole,
        );
    }
}

/// The center and thickness of a horizontal line centered on `y` and
/// `thickness` thick, its edges moved to whole device pixels of `cx` (at
/// least one pixel thick), as browsers and AppKit snap underlines: a
/// 1 pt line at 2x covers two whole rows instead of greying three.
fn snap_line(cx: &CGContext, y: CGFloat, thickness: CGFloat) -> (CGFloat, CGFloat) {
    let c = Some(cx);
    let rect = CGRect::new(
        CGPoint::new(0.0, y - thickness / 2.0),
        CGSize::new(1.0, thickness),
    );
    let device = CGContext::convert_rect_to_device_space(c, rect);
    let (top, bottom) = (device.origin.y, device.origin.y + device.size.height);
    if !(top.is_finite() && bottom.is_finite()) || device.size.width <= 0.0 {
        return (y, thickness);
    }
    // The thickness first, so every line of a paragraph gets the same
    // whole number of pixels wherever its baseline falls.
    let height = (bottom - top).round().max(1.0);
    let top = top.round();
    let bottom = top + height;
    let snapped = CGContext::convert_rect_to_user_space(
        c,
        CGRect::new(
            CGPoint::new(device.origin.x, top),
            CGSize::new(device.size.width, bottom - top),
        ),
    );
    (
        snapped.origin.y + snapped.size.height / 2.0,
        snapped.size.height.abs(),
    )
}

/// How far the bottom of an underline drawn by the backends (y-up text
/// space, `stroke_decoration`) reaches below the baseline in `font`:
/// `style`, `thickness` (0: the font's) and `offset` (NaN: none) as
/// encoded by the text engine (`decoration_key`), a pixel more for
/// antialiasing. A text view lets its content draw this far under its
/// frame, whose bottom is no higher than the last baseline.
pub fn underline_reach(font: &CTFont, style: i32, thickness: CGFloat, offset: CGFloat) -> CGFloat {
    run_underline(font, style, thickness, offset).reach()
}

/// The underline of a run in `font` before it joins its neighbors'
/// ([`line_underlines`]): `style`, `thickness` (0: the font's) and
/// `offset` (NaN: none) as the text engine encodes them.
pub fn run_underline(
    font: &CTFont,
    style: i32,
    thickness: CGFloat,
    offset: CGFloat,
) -> RunUnderline {
    let thickness = if thickness > 0.0 {
        thickness
    } else {
        underline_thickness(font)
    };
    let center = if offset.is_nan() {
        underline_below(font, thickness)
    } else {
        offset + thickness / 2.0
    };
    RunUnderline {
        below: center,
        thickness,
        style,
        shift: 0.0,
        left: 0.0,
        width: 0.0,
        space: 0.0,
        extend: 0.0,
    }
}

/// A run's underline as the backends draw it (y-up text space).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RunUnderline {
    /// How far below the baseline its center goes.
    pub below: CGFloat,
    pub thickness: CGFloat,
    /// The decoration style, as `decoration_key` encodes it.
    pub style: i32,
    /// The run's baseline shift (up), which its line goes with.
    pub shift: CGFloat,
    /// The run's left edge and width ([`RunSpans::whole`]; 0 wide when it has
    /// none), so that drawing it does not measure it again.
    pub left: CGFloat,
    pub width: CGFloat,
    /// The space before the run's glyphs ([`space_before_run`]).
    pub space: CGFloat,
    /// How much longer the line of the stretch that ends the run on the
    /// right is drawn: to the left edge of the next run sharing its line,
    /// across the room CoreText leaves between a CJK and a Latin run
    /// (`中文 gypsy` in an English locale), which no run's bounds hold.
    pub extend: CGFloat,
}

impl RunUnderline {
    /// How far its bottom reaches below the baseline, a pixel more for
    /// antialiasing: double lines go a thickness lower, a wave 1.5
    /// (`stroke_decoration`).
    pub fn reach(&self) -> CGFloat {
        let spread = match self.style {
            1 => self.thickness,
            4 => self.thickness * 1.5,
            _ => 0.0,
        };
        (self.below + spread + self.thickness / 2.0 + 1.0 - self.shift.min(0.0)).max(0.0)
    }
}

/// The underlines of the runs of `line`, by run (`None`: not underlined).
///
/// Neighboring runs underlined at the default position and thickness (no
/// `underlineOffset` or `textDecorationThickness`) and in one style share
/// one line, at the lowest of
/// their positions (`underline_below`) and in the thickest of their
/// thicknesses: a run in a fallback font (`中文` in a Latin span, or the
/// other way around) puts its own lower or thinner, and the line would
/// step where the font changes.
pub fn line_underlines(line: &CTLine) -> Vec<Option<RunUnderline>> {
    underlines(line, true)
}

/// [`line_underlines`], without looking for the runs' `left`, `width`,
/// `space` and `extend` (all 0) unless `edges`.
fn underlines(line: &CTLine, edges: bool) -> Vec<Option<RunUnderline>> {
    // Each run's own, whether it takes the default position, and its left
    // and right edges.
    type Own = Option<(RunUnderline, bool, (CGFloat, CGFloat))>;
    let mut own: Vec<Own> = Vec::new();
    // SAFETY: the line's own run array (of CTRuns) and their attribute
    // dictionaries, whose values have the types the text engines set.
    unsafe {
        let runs = line.glyph_runs();
        let mut spans = RunSpans::new(&runs);
        for i in 0..runs.count() {
            let run = &*runs.value_at_index(i).cast::<CTRun>();
            let attributes = run.attributes();
            let attributes: &CFDictionary<CFString, CFType> = attributes.cast_unchecked();
            if attributes.get(underline_key()).is_none() || is_attachment_run(run) {
                own.push(None);
                continue;
            }
            let Some(font) = attributes
                .get(kCTFontAttributeName)
                .and_then(|f| f.downcast::<CTFont>().ok())
            else {
                own.push(None);
                continue;
            };
            let (mut style, mut thickness, mut offset) = (0, 0.0, CGFloat::NAN);
            if let Some(d) = attributes
                .get(decoration_key())
                .and_then(|d| d.downcast::<objc2_core_foundation::CFArray>().ok())
            {
                let n = |i: CFIndex| {
                    (*d.value_at_index(i)
                        .cast::<objc2_core_foundation::CFNumber>())
                    .as_cgfloat()
                    .unwrap_or(0.0)
                };
                style = n(0) as i32;
                thickness = n(1);
                offset = n(2);
            }
            let default = offset.is_nan() && thickness <= 0.0;
            if thickness <= 0.0 {
                thickness = underline_thickness(&font);
            }
            let shift = baseline_shift(attributes);
            let below = if offset.is_nan() {
                underline_below(&font, thickness)
            } else {
                offset + thickness / 2.0
            };
            let (left, width, space) = edges
                .then(|| spans.whole(i))
                .flatten()
                .unwrap_or((0.0, 0.0, 0.0));
            own.push(Some((
                RunUnderline {
                    below,
                    thickness,
                    style,
                    shift,
                    left,
                    width,
                    space,
                    extend: 0.0,
                },
                default,
                (left, left + width),
            )));
        }
    }
    let mut out: Vec<Option<RunUnderline>> = own.iter().map(|u| u.map(|(u, ..)| u)).collect();
    let mut i = 0;
    while i < own.len() {
        let Some((first, true, _)) = own[i] else {
            i += 1;
            continue;
        };
        let mut end = i + 1;
        while matches!(own.get(end), Some(Some((u, true, _))) if u.style == first.style) {
            end += 1;
        }
        if end - i > 1 {
            let group = || own[i..end].iter().flatten();
            let thickness = group().map(|(u, ..)| u.thickness).fold(0.0, CGFloat::max);
            let top = group()
                .map(|(u, ..)| u.below - u.thickness / 2.0)
                .fold(CGFloat::MIN, CGFloat::max);
            // A gap narrower than this between runs is CoreText's spacing,
            // not the text's: about a fifth of an em (a default line is a
            // sixteenth of an em thick).
            let gap = thickness * 16.0 / 5.0;
            for (u, o) in out[i..end].iter_mut().zip(&own[i..end]) {
                let (Some(u), Some((.., (_, right)))) = (u, o) else {
                    continue;
                };
                let right = *right;
                u.below = top + thickness / 2.0;
                u.thickness = thickness;
                if let Some(next) = group()
                    .map(|&(_, _, (left, _))| left)
                    .filter(|&left| left > right - 0.5)
                    .min_by(CGFloat::total_cmp)
                    && next - right <= gap
                {
                    u.extend = (next - right).max(0.0);
                }
            }
        }
        i = end;
    }
    out
}

/// How far the underlines of `line` reach below its baseline
/// ([`RunUnderline::reach`]; 0 when none is underlined).
pub fn line_underline_reach(line: &CTLine) -> CGFloat {
    underlines(line, false)
        .iter()
        .flatten()
        .map(RunUnderline::reach)
        .fold(0.0, CGFloat::max)
}

/// Where the glyphs of `line` cross a solid underline whose center is
/// `below` the baseline and `thickness` thick (y-up text space, x from the
/// line's origin), each widened by the clearance browsers and CoreText
/// leave (`nsh_core::SkipInk`): the line is drawn outside them, so the
/// descenders of `g j p q y` sit over a gap instead of across the line.
/// Attachments and runs whose font has no outlines (color emoji) are
/// skipped.
pub fn ink_gaps(line: &CTLine, below: CGFloat, thickness: CGFloat) -> Vec<(f32, f32)> {
    let mut gaps = Vec::new();
    let mut glyphs: Vec<u16> = Vec::new();
    let mut positions: Vec<CGPoint> = Vec::new();
    let top = (below - thickness / 2.0) as f32;
    // SAFETY: the line's own run array (of CTRuns), their attribute
    // dictionaries, and buffers of each run's glyph count.
    unsafe {
        let runs = line.glyph_runs();
        for i in 0..runs.count() {
            let run = &*runs.value_at_index(i).cast::<CTRun>();
            if is_attachment_run(run) {
                continue;
            }
            let attributes = run.attributes();
            let attributes: &CFDictionary<CFString, CFType> = attributes.cast_unchecked();
            let Some(font) = attributes
                .get(kCTFontAttributeName)
                .and_then(|f| f.downcast::<CTFont>().ok())
            else {
                continue;
            };
            let n = run.glyph_count();
            if n <= 0 {
                continue;
            }
            glyphs.resize(n as usize, 0);
            positions.resize(n as usize, CGPoint::default());
            let all = CFRange {
                location: 0,
                length: 0,
            };
            run.glyphs(all, NonNull::new_unchecked(glyphs.as_mut_ptr()));
            run.positions(all, NonNull::new_unchecked(positions.as_mut_ptr()));
            let size = font.size() as f32;
            let band = nsh_core::SkipInk::band(top, thickness as f32, size);
            for (&glyph, p) in glyphs.iter().zip(&positions) {
                // CJK glyphs are drawn over (`SkipInk::draws_over`): the
                // font's own advance, not the spacing letter-spacing adds.
                let advance = font.advances_for_glyphs(
                    objc2_core_text::CTFontOrientation::Horizontal,
                    NonNull::from(&glyph),
                    std::ptr::null_mut(),
                    1,
                );
                if nsh_core::SkipInk::draws_over(advance as f32, size) {
                    continue;
                }
                // The band relative to the glyph's own baseline.
                let dy = p.y as f32;
                let at = nsh_core::SkipInk {
                    top: band.top + dy,
                    bottom: band.bottom + dy,
                    pad: band.pad,
                };
                let span = glyph_crossing(&font, glyph, at.top, at.bottom);
                band.push(
                    &mut gaps,
                    span.map(|(l, r)| (p.x as f32 + l, p.x as f32 + r)),
                );
            }
        }
    }
    gaps
}

/// The left and right x (from its origin) of where `glyph`'s outline in
/// `font` crosses the band `top..bottom` below its baseline (y down).
/// Cached per font object, glyph and band on each thread: every
/// underlined line asks on every draw, and CoreText hands runs the same
/// font objects.
fn glyph_crossing(font: &CTFont, glyph: u16, top: f32, bottom: f32) -> Option<(f32, f32)> {
    use std::{cell::RefCell, collections::HashMap};

    use objc2_core_foundation::Type;
    type Key = (usize, u16, u32, u32);
    type Spans = HashMap<Key, Option<(f32, f32)>>;
    type Fonts = HashMap<usize, CFRetained<CTFont>>;
    thread_local! {
        // By font address, the font kept alive with the cache so that the
        // address is not reused while its entries are here.
        static CACHE: RefCell<(Spans, Fonts)> =
            RefCell::new((HashMap::new(), HashMap::new()));
    }
    let key = (
        font as *const CTFont as usize,
        glyph,
        top.to_bits(),
        bottom.to_bits(),
    );
    if let Some(span) = CACHE.with_borrow(|c| c.0.get(&key).copied()) {
        return span;
    }
    let span = measure_glyph_crossing(font, glyph, top, bottom);
    CACHE.with_borrow_mut(|(spans, fonts)| {
        if spans.len() >= 4096 || fonts.len() >= 256 {
            spans.clear();
            fonts.clear();
        }
        fonts.entry(key.0).or_insert_with(|| font.retain());
        spans.insert(key, span);
    });
    span
}

fn measure_glyph_crossing(font: &CTFont, glyph: u16, top: f32, bottom: f32) -> Option<(f32, f32)> {
    use std::ffi::c_void;

    use objc2_core_graphics::{CGPathElement, CGPathElementType};

    struct Walk {
        band: nsh_core::SkipInk,
        start: (f32, f32),
        at: (f32, f32),
        span: Option<(f32, f32)>,
    }
    impl Walk {
        /// To `to` (y down) along a straight segment.
        fn line(&mut self, to: (f32, f32)) {
            if let Some((l, r)) = self.band.segment(self.at.0, self.at.1, to.0, to.1) {
                self.span = Some(self.span.map_or((l, r), |(a, b)| (a.min(l), b.max(r))));
            }
            self.at = to;
        }
    }
    unsafe extern "C-unwind" fn each(info: *mut c_void, element: NonNull<CGPathElement>) {
        // SAFETY: `info` is the `Walk` below; CoreGraphics hands each
        // element with the points its type has.
        let (walk, element) = unsafe { (&mut *info.cast::<Walk>(), element.as_ref()) };
        let point = |i: usize| {
            // SAFETY: as above.
            let p = unsafe { *element.points.as_ptr().add(i) };
            (p.x as f32, -p.y as f32)
        };
        // Curves are walked as 8 straight steps: enough for where a
        // stroke crosses a band a point or two high.
        let curve = |walk: &mut Walk, c: &[(f32, f32)]| {
            let from = walk.at;
            for k in 1..=8 {
                let t = k as f32 / 8.0;
                let u = 1.0 - t;
                let p = match c {
                    [c1, to] => (
                        u * u * from.0 + 2.0 * u * t * c1.0 + t * t * to.0,
                        u * u * from.1 + 2.0 * u * t * c1.1 + t * t * to.1,
                    ),
                    [c1, c2, to] => (
                        u * u * u * from.0
                            + 3.0 * u * u * t * c1.0
                            + 3.0 * u * t * t * c2.0
                            + t * t * t * to.0,
                        u * u * u * from.1
                            + 3.0 * u * u * t * c1.1
                            + 3.0 * u * t * t * c2.1
                            + t * t * t * to.1,
                    ),
                    _ => return,
                };
                walk.line(p);
            }
        };
        match element.r#type {
            CGPathElementType::MoveToPoint => {
                walk.start = point(0);
                walk.at = walk.start;
            }
            CGPathElementType::AddLineToPoint => walk.line(point(0)),
            CGPathElementType::AddQuadCurveToPoint => curve(walk, &[point(0), point(1)]),
            CGPathElementType::AddCurveToPoint => curve(walk, &[point(0), point(1), point(2)]),
            CGPathElementType::CloseSubpath => walk.line(walk.start),
            _ => {}
        }
    }
    // SAFETY: a glyph path of a live font, no matrix.
    let path = unsafe { font.path_for_glyph(glyph, std::ptr::null()) }?;
    let mut walk = Walk {
        band: nsh_core::SkipInk {
            top,
            bottom,
            pad: 0.0,
        },
        start: (0.0, 0.0),
        at: (0.0, 0.0),
        span: None,
    };
    // SAFETY: `walk` outlives the call, which does not keep `info`.
    unsafe { CGPath::apply(Some(&path), (&raw mut walk).cast(), Some(each)) };
    walk.span
}

/// One decoration line centered on `y` (y-up), `style` as encoded by the
/// text engine: solid, double, dotted, dashed, wavy. It is the stretch from
/// `x` of a line `whole` (left edge and width) the dashes are laid out over:
/// the text of one span takes a run per font, and its line is one
/// ([`nsh_core::decoration_strokes`]).
#[allow(clippy::too_many_arguments)]
pub fn stroke_decoration(
    cx: &CGContext,
    color: &CGColor,
    style: i32,
    x: CGFloat,
    y: CGFloat,
    width: CGFloat,
    thickness: CGFloat,
    whole: (CGFloat, CGFloat),
) {
    let c = Some(cx);
    CGContext::save_g_state(c);
    CGContext::set_stroke_color_with_color(c, Some(color));
    CGContext::set_line_width(c, thickness);
    if style == 0 {
        // The same pixels as a path of it, for less.
        let ends = [CGPoint::new(x, y), CGPoint::new(x + width, y)];
        // SAFETY: two points.
        unsafe { CGContext::stroke_line_segments(c, ends.as_ptr(), ends.len()) };
        CGContext::restore_g_state(c);
        return;
    }
    let line = |y: CGFloat| {
        CGContext::move_to_point(c, x, y);
        CGContext::add_line_to_point(c, x + width, y);
    };
    match style {
        1 => {
            // Two lines a thickness apart.
            line(y + thickness);
            line(y - thickness);
        }
        2 => {
            let pattern = [0.0, thickness * 2.0];
            // SAFETY: a two-element pattern.
            unsafe { CGContext::set_line_dash(c, 0.0, pattern.as_ptr(), 2) };
            CGContext::set_line_cap(c, CGLineCap::Round);
            line(y);
        }
        3 => {
            // Whole dashes at both ends of the whole line; this stretch
            // starts `x - left` into it.
            let (left, length) = whole;
            let dashes = nsh_core::DecorationDashes::new(
                nsh_core::Points(length as f32),
                nsh_core::Points(thickness as f32),
            );
            if dashes.count > 1 {
                let pattern = [CGFloat::from(dashes.dash.0), CGFloat::from(dashes.gap.0)];
                // SAFETY: a two-element pattern.
                unsafe { CGContext::set_line_dash(c, x - left, pattern.as_ptr(), 2) };
            }
            line(y);
        }
        4 => {
            // A sine wave, one period per four thicknesses.
            let amplitude = thickness * 1.5;
            let period = (thickness * 4.0).max(4.0);
            let steps = ((width / period) * 8.0).ceil().max(2.0) as usize;
            CGContext::move_to_point(c, x, y);
            for i in 1..=steps {
                let t = width * i as CGFloat / steps as CGFloat;
                let phase = t / period * std::f64::consts::TAU;
                CGContext::add_line_to_point(c, x + t, y + amplitude * phase.sin());
            }
        }
        _ => line(y),
    }
    CGContext::stroke_path(c);
    CGContext::restore_g_state(c);
}

/// Paragraph base direction for the paragraph containing `utf16_offset`, using
/// Unicode UAX #9 rules P2 and P3 (the first strong character outside isolates).
pub fn natural_rtl_at(text: &str, utf16_offset: usize) -> bool {
    use unicode_bidi::{BidiClass, bidi_class};

    let mut paragraph_start = 0;
    let mut utf16 = 0;
    let mut iter = text.char_indices().peekable();
    while let Some((_, ch)) = iter.next() {
        if utf16 >= utf16_offset {
            break;
        }
        utf16 += ch.len_utf16();
        let is_sep = match ch {
            '\r' => {
                if let Some(&(_, '\n')) = iter.peek() {
                    let (_, lf) = iter.next().expect("peeked");
                    utf16 += lf.len_utf16();
                }
                true
            }
            '\n' | '\u{0085}' | '\u{2029}' => true,
            _ => false,
        };
        if is_sep && utf16 <= utf16_offset {
            paragraph_start = iter.peek().map_or(text.len(), |&(next_byte, _)| next_byte);
        }
    }

    let mut isolate_depth = 0usize;
    for ch in text[paragraph_start..].chars() {
        match ch {
            '\n' | '\r' | '\u{0085}' | '\u{2029}' => break,
            // LRI, RLI, FSI open an explicit directional isolate (UAX #9 P2).
            '\u{2066}' | '\u{2067}' | '\u{2068}' => {
                isolate_depth += 1;
                continue;
            }
            // PDI closes the innermost isolate.
            '\u{2069}' => {
                isolate_depth = isolate_depth.saturating_sub(1);
                continue;
            }
            _ => {}
        }
        if isolate_depth > 0 {
            continue;
        }
        match bidi_class(ch) {
            BidiClass::R | BidiClass::AL => return true,
            BidiClass::L => return false,
            _ => {}
        }
    }
    false
}

/// Resolved base writing direction (`true` = RTL) for the paragraph at
/// `utf16_offset`.
pub fn paragraph_is_rtl(writing_direction: Option<bool>, text: &str, utf16_offset: usize) -> bool {
    writing_direction.unwrap_or_else(|| natural_rtl_at(text, utf16_offset))
}

/// Whether a UTF-16 unit ends a paragraph (bidi class B: `\n`, `\r`,
/// U+2029, ...; all in the BMP, so one unit each).
pub fn ends_paragraph(unit: u16) -> bool {
    char::from_u32(unit.into())
        .is_some_and(|c| unicode_bidi::bidi_class(c) == unicode_bidi::BidiClass::B)
}

/// The last UTF-16 unit of the characters `range` of `string`.
fn last_unit(string: &CFAttributedString, range: CFRange) -> Option<u16> {
    let end = range.location + range.length;
    let chars = string.string()?;
    (end > range.location.max(0) && end <= chars.length())
        // SAFETY: an index within the string.
        .then(|| unsafe { chars.character_at_index(end - 1) })
}

/// Whether the characters `range` of `string` end with a paragraph
/// separator ([`ends_paragraph`]; not U+2028, which breaks a line inside
/// its paragraph).
pub fn line_ends_paragraph(string: &CFAttributedString, range: CFRange) -> bool {
    last_unit(string, range).is_some_and(ends_paragraph)
}

/// Whether the characters `range` of `string` end with a mandatory line
/// break (one that [`segment_content_end`] finds). Reads one character,
/// however long the text is.
pub fn line_ends_at_break(string: &CFAttributedString, range: CFRange) -> bool {
    last_unit(string, range).is_some_and(|unit| hard_break_set().is_character_member(unit))
}

/// UTF-16 end of the mandatory-break segment starting at `start` (the
/// offset of the next mandatory line break at or after `start`, or the
/// string's length): a line's text never reaches past this onto a later one.
/// Found by CoreFoundation in one C call over its cached character set.
pub fn segment_content_end(source: &CFAttributedString, start: CFIndex) -> CFIndex {
    let len = source.length();
    let start = start.clamp(0, len);
    if start >= len {
        return len;
    }
    let Some(chars) = source.string() else {
        return len;
    };
    let mut found = CFRange {
        location: len,
        length: 0,
    };
    // SAFETY: valid string, cached character set and out range.
    let hit = unsafe {
        chars.find_character_from_set(
            Some(hard_break_set()),
            CFRange {
                location: start,
                length: len - start,
            },
            objc2_core_foundation::CFStringCompareFlags::empty(),
            &mut found,
        )
    };
    if hit { found.location } else { len }
}

/// Whether `line` draws an ellipsis token run (marked with [`ellipsis_key`]).
pub fn line_has_ellipsis_token(line: &CTLine) -> bool {
    let token: *const CFString = ellipsis_key();
    // SAFETY: `line` is a valid CoreText line.
    unsafe {
        let runs = line.glyph_runs();
        for i in 0..runs.count() {
            let run = &*runs.value_at_index(i).cast::<CTRun>();
            if run.attributes().contains_ptr_key(token.cast()) {
                return true;
            }
        }
    }
    false
}

/// The line's typographic width with its trailing whitespace.
fn line_width(line: &CTLine) -> CGFloat {
    // SAFETY: `line` is a live CTLine; null out-params.
    unsafe {
        line.typographic_bounds(
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    }
}

/// The line's typographic width without its trailing whitespace, as drawn.
pub fn trimmed_line_width(line: &CTLine) -> CGFloat {
    // SAFETY: `line` is a live CTLine.
    line_width(line) - unsafe { line.trailing_whitespace_width() }
}

/// How many UTF-16 units of whitespace `text` ends with, or 0 where they are
/// all line breaks: those have no width for a cut line to be wider by.
pub fn trailing_whitespace(text: &str) -> CFIndex {
    let end = &text[text.trim_end().len()..];
    if end.chars().all(|c| matches!(c, '\n' | '\r')) {
        return 0;
    }
    // Every whitespace character is one unit.
    end.chars().count() as CFIndex
}

/// A line as cut to a box, and its typographic width with its trailing
/// whitespace: read to cut it, so its caller need not read it again.
pub type CutLine = (CFRetained<CTLine>, CGFloat);

fn with_width(line: CFRetained<CTLine>) -> CutLine {
    let width = line_width(&line);
    (line, width)
}

/// `line` cut to `width` with `token` where `CTLineCreateTruncatedLine` cuts
/// it, but never drawn wider than `width`. CoreText looks for the cut as if
/// the text ended there, where the system font sets a fullwidth mark (`，`,
/// `。`) of a Chinese or Japanese text half as wide, then draws the mark
/// whole before the token. It also lets a line cut in its middle be wider by
/// the whitespace that ends `line`, and one cut at its end
/// ([`truncated_rest`]). The cut moves back until the line fits.
fn truncated_line(
    line: &CTLine,
    width: CGFloat,
    kind: objc2_core_text::CTLineTruncationType,
    token: &CTLine,
) -> Option<CutLine> {
    let mut limit = width;
    // SAFETY: valid lines.
    let mut cut = unsafe { line.truncated_line(limit, kind, Some(token)) }.map(with_width)?;
    loop {
        let mut over = cut.1 - width;
        if over > 0.01 {
            // The whitespace at its end is not drawn.
            // SAFETY: valid line.
            over -= unsafe { cut.0.trailing_whitespace_width() };
        }
        if over <= 0.01 {
            return Some(cut);
        }
        // At least a point at a time, so it takes few steps.
        limit -= over.max(1.0);
        if kind == objc2_core_text::CTLineTruncationType::Middle {
            // At once by the whitespace CoreText lets it be wider by.
            // SAFETY: valid line.
            limit = limit.min(width - unsafe { line.trailing_whitespace_width() });
        }
        // SAFETY: valid lines.
        match unsafe { line.truncated_line(limit, kind, Some(token)) } {
            Some(shorter) => cut = with_width(shorter),
            // Too narrow for the token alone.
            None => return Some(cut),
        }
    }
}

/// `rest`, the text of `typesetter` from some character on in one line, cut
/// to `width` with `token` and never drawn wider. `trailing` is how many
/// units of whitespace end the text ([`trailing_whitespace`]). CoreText lets
/// a line cut at its end be wider by them, so `rest` is cut to that much
/// less. Only where that leaves no line that fits (a box barely wider than
/// the token), or the text fits without them, is it typeset without them.
pub fn truncated_rest(
    typesetter: &objc2_core_text::CTTypesetter,
    rest: &CTLine,
    trailing: CFIndex,
    width: CGFloat,
    kind: objc2_core_text::CTLineTruncationType,
    token: &CTLine,
) -> Option<CutLine> {
    if trailing == 0 || kind != objc2_core_text::CTLineTruncationType::End {
        return truncated_line(rest, width, kind, token);
    }
    // SAFETY: valid lines.
    let spaces = unsafe { rest.trailing_whitespace_width() };
    if line_width(rest) - spaces > width
        && let Some(cut) =
            unsafe { rest.truncated_line(width - spaces, kind, Some(token)) }.map(with_width)
        && cut.1 <= width + 0.01
    {
        return Some(cut);
    }
    // SAFETY: a valid line of the typesetter's; an empty range is all of the
    // rest, which is then whitespace.
    let content = unsafe {
        let CFRange { location, length } = rest.string_range();
        typesetter.line(CFRange {
            location,
            length: (length - trailing).max(0),
        })
    };
    truncated_line(&content, width, kind, token)
}

/// The last line of a text cut by `numberOfLines` or the box's height, shared
/// by `truncate` and `truncation_growth` so what is measured is what is drawn.
/// `start` is the cut line's source start, `trailing` how many units of
/// whitespace end the text ([`trailing_whitespace`]).
///
/// - Without another paragraph after the line's own (a break that ends the
///   text starts none), and always for `Head` and `Middle`: the rest of the
///   text, cut by [`truncated_rest`] (`Clip`: not cut).
/// - Before another paragraph, which would continue on the line as its break
///   has no width: the line's own paragraph without its trailing whitespace.
///   `Tail` cuts it to `width`, or puts one `…` after it if it fits, as text
///   is left out either way: an empty line is a bare `…`, as with the
///   browser's `-webkit-line-clamp`. `Clip` leaves it as it is (`None` for an
///   empty line, which stays as set).
pub fn clamped_last_line(
    source: &CFAttributedString,
    typesetter: &objc2_core_text::CTTypesetter,
    start: CFIndex,
    trailing: CFIndex,
    ellipsize: nsh_core::EllipsizeMode,
    attr_index: CFIndex,
    width: CGFloat,
) -> Option<CutLine> {
    use objc2_core_foundation::CFNumber;
    use objc2_core_text::CTLineTruncationType;

    let len = source.length();
    let start_c = start.clamp(0, len);
    let seg_end = segment_content_end(source, start_c);
    let chars = source.string();
    // SAFETY: only read at `0..len` below.
    let unit = |i: CFIndex| chars.as_ref().map(|c| unsafe { c.character_at_index(i) });
    let crlf = seg_end + 1 < len && unit(seg_end) == Some(0x0d) && unit(seg_end + 1) == Some(0x0a);
    // A break that ends the text hides nothing: the line is cut as without it.
    if seg_end + if crlf { 2 } else { 1 } >= len
        || matches!(
            ellipsize,
            nsh_core::EllipsizeMode::Head | nsh_core::EllipsizeMode::Middle
        )
    {
        // SAFETY: `start..len` lies within `source`.
        let rest = unsafe {
            typesetter.line(CFRange {
                location: start,
                length: len - start,
            })
        };
        let kind = match ellipsize {
            nsh_core::EllipsizeMode::Tail => Some(CTLineTruncationType::End),
            nsh_core::EllipsizeMode::Head => Some(CTLineTruncationType::Start),
            nsh_core::EllipsizeMode::Middle => Some(CTLineTruncationType::Middle),
            nsh_core::EllipsizeMode::Clip => None,
        };
        let Some(kind) = kind else {
            return Some(with_width(rest));
        };
        // SAFETY: valid token index.
        let token = unsafe { ellipsis_token(source, attr_index) };
        return truncated_rest(typesetter, &rest, trailing, width, kind, &token);
    }

    let mut trim_end = seg_end;
    while trim_end > start_c
        && unit(trim_end - 1)
            .and_then(|u| char::from_u32(u32::from(u)))
            .is_some_and(char::is_whitespace)
    {
        trim_end -= 1;
    }
    // An empty line has no `base`: CoreText takes an empty range for all of
    // the rest, which is the next paragraph.
    let base = (trim_end > start_c).then(|| {
        // SAFETY: `start_c..trim_end` lies within `source`.
        unsafe {
            typesetter.line(CFRange {
                location: start_c,
                length: trim_end - start_c,
            })
        }
    });
    if ellipsize == nsh_core::EllipsizeMode::Clip {
        return base.map(with_width);
    }
    // `Tail`: cut `base` (`start_c..trim_end`) to `width` with CoreText first;
    // when `base` is wider than the box it adds the token itself.
    let idx = attr_index.clamp(0, (len - 1).max(0));
    // SAFETY: `idx` lies below `len`.
    let token = unsafe { ellipsis_token(source, idx) };
    if let Some(cut) =
        base.and_then(|base| truncated_line(&base, width, CTLineTruncationType::End, &token))
        && line_has_ellipsis_token(&cut.0)
    {
        return Some(cut);
    }
    // `base` fits `width` on its own: append `…` once at `trim_end`, typeset
    // once; when that overflows `width` cut that single line to `width`.
    // SAFETY: `trim_end <= len` of `source`.
    let prefix = unsafe {
        CFAttributedString::with_substring(
            None,
            Some(source),
            CFRange {
                location: 0,
                length: trim_end,
            },
        )
    }?;
    let string = CFMutableAttributedString::new(None, 0)?;
    // SAFETY: `trim_end` is `string`'s length and `token_range` lies in it.
    unsafe {
        CFMutableAttributedString::replace_attributed_string(
            Some(&string),
            CFRange {
                location: 0,
                length: 0,
            },
            Some(&prefix),
        );
        CFMutableAttributedString::replace_string(
            Some(&string),
            CFRange {
                location: trim_end,
                length: 0,
            },
            Some(&CFString::from_static_str("\u{2026}")),
        );
    }
    let token_range = CFRange {
        location: trim_end,
        length: 1,
    };
    // SAFETY: `idx` lies below `len` of `source` and `token_range` in `string`.
    unsafe {
        if let Some(attributes) = source.attributes(idx, std::ptr::null_mut()) {
            CFMutableAttributedString::set_attributes(
                Some(&string),
                token_range,
                Some(&attributes),
                false,
            );
        }
        CFMutableAttributedString::set_attribute(
            Some(&string),
            token_range,
            Some(ellipsis_key()),
            Some(CFNumber::new_i32(1).as_ref()),
        );
    }
    // SAFETY: `start_c..trim_end + 1` lies within `string`.
    let joined = with_width(unsafe {
        CTFramesetter::with_attributed_string(&string)
            .typesetter()
            .line(CFRange {
                location: start_c,
                length: trim_end + 1 - start_c,
            })
    });
    if joined.1 <= width {
        return Some(joined);
    }
    truncated_line(&joined.0, width, CTLineTruncationType::End, &token).or(Some(joined))
}

/// A strong right-to-left character (Hebrew, Arabic and the scripts near
/// them), or one in a block that may hold one: a paragraph it starts lays
/// out right to left.
pub fn starts_rtl(c: char) -> bool {
    matches!(c as u32,
        0x0590..=0x08FF | 0x200F | 0x202B | 0x202E | 0x2067 | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF
            | 0x10800..=0x10FFF | 0x1E800..=0x1EFFF)
}

/// CoreText flush factor matching `CTParagraphStyle`'s alignment and writing
/// direction for a line (in particular, a truncated last line).
pub fn flush_factor(align: TextAlign, layout_rtl: bool, paragraph_rtl: bool) -> CGFloat {
    match align {
        TextAlign::Left => 0.0,
        TextAlign::Center => 0.5,
        TextAlign::Right => 1.0,
        TextAlign::Auto => {
            if layout_rtl || paragraph_rtl {
                1.0
            } else {
                0.0
            }
        }
        TextAlign::Justify => {
            if paragraph_rtl {
                1.0
            } else {
                0.0
            }
        }
    }
}

/// Pen origin x for a truncated or clipped `line` in a box `width` wide.
///
/// # Safety
///
/// `line` must be a valid CoreText line.
pub unsafe fn truncated_line_x(
    line: &CTLine,
    align: TextAlign,
    layout_rtl: bool,
    paragraph_rtl: bool,
    width: CGFloat,
) -> CGFloat {
    let flush = flush_factor(align, layout_rtl, paragraph_rtl);
    // SAFETY: caller guarantees `line` is valid.
    let right_flush = unsafe { line.pen_offset_for_flush(1.0, width) };
    if right_flush < 0.0 {
        // A clipped line wider than the box starts at its inline start edge and
        // overflows its inline end edge (the right edge for RTL paragraphs /
        // RTL Auto layouts, `x = 0` for LTR).
        let rtl_start = match align {
            TextAlign::Auto => layout_rtl || paragraph_rtl,
            _ => paragraph_rtl,
        };
        if rtl_start { right_flush } else { 0.0 }
    } else if flush == 0.0 {
        0.0
    } else {
        // SAFETY: caller guarantees `line` is valid.
        unsafe { line.pen_offset_for_flush(flush, width) }
    }
}

const MAX_CACHED_RUN_FONTS: usize = 4;

#[derive(Default)]
struct RunFonts {
    fonts: [Option<CFRetained<CTFont>>; MAX_CACHED_RUN_FONTS],
    len: u8,
}

impl RunFonts {
    fn matches(&self, ptrs: &[*const CTFont; MAX_CACHED_RUN_FONTS], len: u8) -> bool {
        if self.len != len {
            return false;
        }
        for (font, &ptr) in self.fonts.iter().zip(ptrs).take(usize::from(len)) {
            let Some(cached) = font.as_deref() else {
                return false;
            };
            if !std::ptr::eq(cached, ptr) {
                return false;
            }
        }
        true
    }

    /// Collects the deduplicated `CTFont`s of `line`'s runs, returning `None`
    /// when `line` has no runs, a run lacks a font, or more than
    /// [`MAX_CACHED_RUN_FONTS`] distinct fonts appear.
    ///
    /// # Safety
    ///
    /// `line` must be a valid CoreText line.
    unsafe fn from_line(line: &CTLine) -> Option<Self> {
        // SAFETY: valid line; its run array and font attributes.
        unsafe {
            let runs = line.glyph_runs();
            let count = runs.count();
            if count <= 0 {
                return None;
            }
            let mut out = Self::default();
            for i in 0..count {
                let run = &*runs.value_at_index(i).cast::<CTRun>();
                let attributes = run.attributes();
                let attributes: &CFDictionary<CFString, CFType> = attributes.cast_unchecked();
                let font = attributes
                    .get(kCTFontAttributeName)
                    .and_then(|f| f.downcast::<CTFont>().ok())?;
                let ptr = (&*font) as *const CTFont;
                if out.fonts[..usize::from(out.len)]
                    .iter()
                    .flatten()
                    .any(|existing| std::ptr::eq(&**existing, ptr))
                {
                    continue;
                }
                let slot = usize::from(out.len);
                if slot >= MAX_CACHED_RUN_FONTS {
                    return None;
                }
                out.fonts[slot] = Some(font);
                out.len += 1;
            }
            Some(out)
        }
    }
}

/// One-entry cache of `(up, down)` truncation growth keyed by the
/// deduplicated resolved `CTFont`s of `set` and `shown`, valid for a single
/// uniform-style, attachment-free `Prepared` text when neither line contains
/// a hard break.
pub struct TruncationGrowthCache {
    set: RunFonts,
    shown: RunFonts,
    growth: (CGFloat, CGFloat),
}

// SAFETY: `CTFont` is immutable and thread-safe; the cache is only accessed
// under `Prepared::typesetting`'s lock (macOS) or engine-thread `RefCell` (iOS).
unsafe impl Send for TruncationGrowthCache {}

/// Collects the deduplicated raw `CTFont` pointers of `line`'s runs on the
/// stack without incrementing refcounts for the cache probe.
///
/// # Safety
///
/// `line` must be a valid CoreText line.
unsafe fn collect_run_font_ptrs(
    line: &CTLine,
) -> Option<([*const CTFont; MAX_CACHED_RUN_FONTS], u8)> {
    // SAFETY: valid line; its run array and font attributes.
    unsafe {
        let runs = line.glyph_runs();
        let count = runs.count();
        if count <= 0 {
            return None;
        }
        let mut ptrs = [std::ptr::null::<CTFont>(); MAX_CACHED_RUN_FONTS];
        let mut len = 0u8;
        for i in 0..count {
            let run = &*runs.value_at_index(i).cast::<CTRun>();
            let attributes = run.attributes();
            let attributes: &CFDictionary<CFString, CFType> = attributes.cast_unchecked();
            let font = attributes
                .get(kCTFontAttributeName)
                .and_then(|f| f.downcast::<CTFont>().ok())?;
            let ptr = (&*font) as *const CTFont;
            if ptrs[..usize::from(len)].contains(&ptr) {
                continue;
            }
            let slot = usize::from(len);
            if slot >= MAX_CACHED_RUN_FONTS {
                return None;
            }
            ptrs[slot] = ptr;
            len += 1;
        }
        Some((ptrs, len))
    }
}

/// How much more room the truncated last line `shown` needs above and below
/// its baseline than `set`, the line a frame typeset in its place (`(0, 0)`
/// when it needs none). A head or middle ellipsis keeps the end of the
/// text: a larger font or a taller attachment there is not on `set`.
/// Measuring and laying out a text both ask this, so the box a text
/// measures holds the line it draws.
///
/// Under a fixed `lineHeight` (`MaximumLineHeight`), if either `set` or
/// `shown` has a font ascent exceeding `MaximumLineHeight` (which clamps
/// descent negative in CoreText), `truncated_line_growth` reports `(0.0, 0.0)`
/// symmetrically rather than clamping one side alone (never growing from an
/// oversized font, even at the `+1 pt` boundary where `up == MaximumLineHeight + 1`).
///
/// # Safety
///
/// `framesetter`, `set`, and `shown` must be valid CoreText objects built
/// from `source` (`shown` may hold an ellipsis token marked with
/// [`ellipsis_key`]).
pub unsafe fn truncated_line_growth(
    framesetter: &CTFramesetter,
    source: &CFAttributedString,
    set: &CTLine,
    shown: &CTLine,
    cache: Option<&mut Option<Box<TruncationGrowthCache>>>,
) -> (CGFloat, CGFloat) {
    // Most truncated lines keep only fonts the set line has. A line of a frame
    // is as tall as the paragraph's `lineHeight`, so its runs tell too.
    // SAFETY: valid lines.
    if unsafe {
        !reaches_past(shown, set) || !metrics_reach_past(line_bounds(shown), run_bounds(set))
    } {
        return (0.0, 0.0);
    }
    // SAFETY: valid lines and source.
    let set_range = unsafe { set.string_range() };
    // SAFETY: valid source and range.
    let set_no_break = set_range.length > 0 && !unsafe { range_has_hard_break(source, set_range) };
    // SAFETY: valid source and lines.
    let cacheable =
        cache.is_some() && set_no_break && !unsafe { line_has_hard_break(source, shown) };
    if cacheable
        && let Some(Some(entry)) = cache.as_deref()
        // SAFETY: valid lines.
        && let (Some((sp, sl)), Some((shp, shl))) =
            unsafe { (collect_run_font_ptrs(set), collect_run_font_ptrs(shown)) }
        && entry.set.matches(&sp, sl)
        && entry.shown.matches(&shp, shl)
    {
        return entry.growth;
    }
    // Compared where a frame places each, under the text's paragraph
    // style: a fixed `lineHeight` keeps a larger font from growing a line
    // (as on any other line), a taller attachment raises that bound. If
    // either side overflows `MaximumLineHeight`, return zero growth rather
    // than clamping one side to `(0, 0)` independently.
    let set_slot = if set_no_break {
        // SAFETY: valid framesetter and single-line range within `source`.
        match unsafe { frame_slot(framesetter, set_range) } {
            // SAFETY: fallback if `set_range` wrapped across lines.
            LineSlot::Wrapped => unsafe { line_slot(source, set) },
            slot => slot,
        }
    } else {
        // SAFETY: the caller's guarantees.
        unsafe { line_slot(source, set) }
    };
    let growth = match set_slot {
        LineSlot::Fit(up, down) => {
            // SAFETY: as above.
            match unsafe { line_slot(source, shown) } {
                LineSlot::Fit(shown_up, shown_down) => {
                    ((shown_up - up).max(0.0), (shown_down - down).max(0.0))
                }
                LineSlot::Overflow | LineSlot::Wrapped => (0.0, 0.0),
            }
        }
        LineSlot::Overflow | LineSlot::Wrapped => (0.0, 0.0),
    };
    if cacheable
        && let Some(slot) = cache
        // SAFETY: valid lines.
        && let (Some(set_fonts), Some(shown_fonts)) =
            unsafe { (RunFonts::from_line(set), RunFonts::from_line(shown)) }
    {
        let entry = TruncationGrowthCache {
            set: set_fonts,
            shown: shown_fonts,
            growth,
        };
        match slot {
            Some(existing) => **existing = entry,
            None => *slot = Some(Box::new(entry)),
        }
    }
    growth
}

/// A marked ellipsis token with the attributes at `index` in `source`.
///
/// # Safety
///
/// `index` must lie within the valid attributed string `source`.
pub unsafe fn ellipsis_token(source: &CFAttributedString, index: CFIndex) -> CFRetained<CTLine> {
    use objc2_core_foundation::CFNumber;
    let string = CFMutableAttributedString::new(None, 0).expect("CFAttributedStringCreateMutable");
    // SAFETY: valid source and index; the token is one UTF-16 unit.
    unsafe {
        CFMutableAttributedString::replace_string(
            Some(&string),
            CFRange {
                location: 0,
                length: 0,
            },
            Some(&CFString::from_static_str("\u{2026}")),
        );
        let range = CFRange {
            location: 0,
            length: 1,
        };
        if let Some(attributes) = source.attributes(index, std::ptr::null_mut()) {
            CFMutableAttributedString::set_attributes(
                Some(&string),
                range,
                Some(&attributes),
                false,
            );
        }
        CFMutableAttributedString::set_attribute(
            Some(&string),
            range,
            Some(ellipsis_key()),
            Some(CFNumber::new_i32(1).as_ref()),
        );
        CTLine::with_attributed_string(&string)
    }
}

/// Make the ellipsis token if it may reach past `than`. A font that has
/// the ellipsis glyph supplies its run's metrics without typesetting a
/// separate line. When the font falls back, or the token inherits a run
/// delegate, only the actual typeset line can answer the question.
///
/// # Safety
///
/// As [`ellipsis_token`]; `than` must be a valid line. `is_attachment`
/// must be true if the token's attributes may contain a run delegate.
pub unsafe fn ellipsis_reaching_past(
    source: &CFAttributedString,
    index: CFIndex,
    is_attachment: bool,
    than: &CTLine,
) -> Option<CFRetained<CTLine>> {
    // SAFETY: valid source, index and line; an immutable CoreText font key.
    unsafe {
        if !is_attachment
            && let Some(font) = source
                .attribute(index, Some(kCTFontAttributeName), std::ptr::null_mut())
                .and_then(|f| f.downcast::<CTFont>().ok())
        {
            let mut character = 0x2026_u16;
            let mut glyph = 0_u16;
            if font.glyphs_for_characters(
                NonNull::from(&mut character),
                NonNull::from(&mut glyph),
                1,
            ) {
                let metrics = (font.ascent(), font.descent(), font.leading());
                return metrics_reach_past(metrics, line_bounds(than))
                    .then(|| ellipsis_token(source, index));
            }
        }
        let token = ellipsis_token(source, index);
        reaches_past(&token, than).then_some(token)
    }
}

/// Whether `line` reaches further above or below its baseline than `than`
/// (its ascent, descent or leading: the largest of its runs').
///
/// # Safety
///
/// Both must be valid lines.
pub unsafe fn reaches_past(line: &CTLine, than: &CTLine) -> bool {
    // SAFETY: valid lines.
    unsafe { metrics_reach_past(line_bounds(line), line_bounds(than)) }
}

/// # Safety
///
/// `line` must be a valid CoreText line.
unsafe fn line_bounds(line: &CTLine) -> (CGFloat, CGFloat, CGFloat) {
    let (mut ascent, mut descent, mut leading) = (0.0, 0.0, 0.0);
    // SAFETY: valid line and out pointers.
    unsafe { line.typographic_bounds(&mut ascent, &mut descent, &mut leading) };
    (ascent, descent, leading)
}

/// How far a run with these attributes is raised above the baseline. A line's
/// typographic bounds include it, a run's do not.
fn baseline_shift(attributes: &CFDictionary<CFString, CFType>) -> CGFloat {
    // SAFETY: an immutable CoreText key.
    attributes
        .get(unsafe { objc2_core_text::kCTBaselineOffsetAttributeName })
        .and_then(|n| n.downcast::<objc2_core_foundation::CFNumber>().ok())
        .and_then(|n| n.as_cgfloat())
        .unwrap_or(0.0)
}

/// How far `line`'s runs reach above and below its baseline, and their largest
/// leading: by their fonts' own metrics, also where a frame set `line` to a
/// fixed `lineHeight`.
///
/// # Safety
///
/// `line` must be a valid CoreText line.
unsafe fn run_bounds(line: &CTLine) -> (CGFloat, CGFloat, CGFloat) {
    let mut largest: (CGFloat, CGFloat, CGFloat) = (0.0, 0.0, 0.0);
    // SAFETY: the line's own run array (of CTRuns) and valid out pointers.
    unsafe {
        let runs = line.glyph_runs();
        for i in 0..runs.count() {
            let run = &*runs.value_at_index(i).cast::<CTRun>();
            let (mut ascent, mut descent, mut leading) = (0.0, 0.0, 0.0);
            let whole = CFRange {
                location: 0,
                length: 0,
            };
            run.typographic_bounds(whole, &mut ascent, &mut descent, &mut leading);
            let shift = baseline_shift(run.attributes().cast_unchecked());
            largest = (
                largest.0.max(ascent + shift),
                largest.1.max(descent - shift),
                largest.2.max(leading),
            );
        }
    }
    largest
}

fn metrics_reach_past(
    (a, d, l): (CGFloat, CGFloat, CGFloat),
    (ascent, descent, leading): (CGFloat, CGFloat, CGFloat),
) -> bool {
    const EPSILON: CGFloat = 1e-3;
    a > ascent + EPSILON || d > descent + EPSILON || l > leading + EPSILON
}

const SLOT_WIDTH: CGFloat = 1.0e7;
const SLOT_HEIGHT: CGFloat = 1.0e6;

fn is_hard_break_unit(unit: u16) -> bool {
    matches!(unit, 0x0b | 0x0c | 0x2028)
        || char::from_u32(unit.into())
            .is_some_and(|c| unicode_bidi::bidi_class(c) == unicode_bidi::BidiClass::B)
}

/// # Safety
///
/// `source` must be valid and `range` must lie within `source`.
unsafe fn range_has_hard_break(source: &CFAttributedString, range: CFRange) -> bool {
    if range.length <= 0 {
        return true;
    }
    let Some(text) = source.string() else {
        return true;
    };
    let end = range.location + range.length;
    for i in range.location..end {
        // SAFETY: `i` lies within `range`, which lies within `source`.
        if is_hard_break_unit(unsafe { text.character_at_index(i) }) {
            return true;
        }
    }
    false
}

/// Where the characters `line` shows of a text `len` UTF-16 units long end:
/// at its ellipsis, if it has one after them.
///
/// # Safety
///
/// `line` must be valid.
unsafe fn shown_end(line: &CTLine, len: CFIndex) -> CFIndex {
    let token: *const CFString = ellipsis_key();
    // SAFETY: the line's own run array (of CTRuns).
    unsafe {
        let runs = line.glyph_runs();
        (0..runs.count())
            .map(|i| &*runs.value_at_index(i).cast::<CTRun>())
            .find(|run| run.attributes().contains_ptr_key(token.cast()))
            .map_or(len, |run| run.string_range().location)
            .clamp(0, len)
    }
}

/// The part of a run's `range` that a text `len` UTF-16 units long has, for a
/// run of a line whose shown characters end at `shown` ([`shown_end`]).
/// CoreText can report the run before an ellipsis as if it held the characters
/// cut after it as well, and one more than the text has.
fn text_range(range: CFRange, shown: CFIndex, len: CFIndex) -> CFRange {
    if range.location < 0 {
        // `kCFNotFound`.
        return CFRange {
            location: 0,
            length: 0,
        };
    }
    let start = range.location.min(len);
    // The runs after an ellipsis at the start or in the middle of a line.
    let limit = if start < shown { shown } else { len };
    let end = range.location.saturating_add(range.length).min(limit);
    CFRange {
        location: start,
        length: (end - start).max(0),
    }
}

/// # Safety
///
/// `source` and `line` must be valid, and `line` made of `source`'s characters.
unsafe fn line_has_hard_break(source: &CFAttributedString, line: &CTLine) -> bool {
    let token: *const CFString = ellipsis_key();
    let len = source.length();
    // SAFETY: valid line and source.
    unsafe {
        let runs = line.glyph_runs();
        for i in 0..runs.count() {
            let run = &*runs.value_at_index(i).cast::<CTRun>();
            if run.attributes().contains_ptr_key(token.cast()) {
                continue;
            }
            // Where the ellipsis is matters only to a run with a break.
            let range = text_range(run.string_range(), len, len);
            if range.length > 0 && range_has_hard_break(source, range) {
                let range = text_range(range, shown_end(line, len), len);
                if range.length > 0 && range_has_hard_break(source, range) {
                    return true;
                }
            }
        }
    }
    false
}

enum LineSlot {
    Fit(CGFloat, CGFloat),
    Overflow,
    Wrapped,
}

/// How far above and below its baseline a single-line frame sets `range` in
/// `framesetter`. Returns `LineSlot::Overflow` when empty or when a fixed
/// `MaximumLineHeight` is exceeded by the line's font ascent (where CoreText
/// clamps descent negative, `down = total - up < 0.0`, so callers treat either
/// side overflowing symmetrically as zero growth instead of depending on a
/// `+1 pt` frame-padding boundary), and `LineSlot::Wrapped` when `range`
/// produced more than one line.
///
/// # Safety
///
/// `framesetter` must be valid and `range` must lie within its string.
unsafe fn frame_slot(framesetter: &CTFramesetter, range: CFRange) -> LineSlot {
    let rect = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(SLOT_WIDTH, SLOT_HEIGHT));
    // SAFETY: valid framesetter, rect path, and range within the string.
    unsafe {
        let path = CGPath::with_rect(rect, std::ptr::null());
        let frame = framesetter.frame(range, &path, None);
        let lines = frame.lines();
        let count = lines.count();
        if count == 0 {
            return LineSlot::Overflow;
        }
        if count > 1 {
            return LineSlot::Wrapped;
        }
        let mut origin = CGPoint::new(0.0, 0.0);
        frame.line_origins(
            CFRange {
                location: 0,
                length: 1,
            },
            NonNull::from(&mut origin),
        );
        let line = &*lines.value_at_index(0).cast::<CTLine>();
        let mut descent = 0.0;
        line.typographic_bounds(std::ptr::null_mut(), &mut descent, std::ptr::null_mut());
        let up = SLOT_HEIGHT - origin.y;
        let total = (up + descent).ceil();
        let down = total - up;
        if down < 0.0 {
            LineSlot::Overflow
        } else {
            LineSlot::Fit(up, down)
        }
    }
}

/// Whether `line`'s already-resolved run attributes can replace `source`'s
/// attributes in [`line_slot`] without losing source-font ascent elevation.
///
/// # Safety
///
/// `source` and `line` must be valid, and `line` made of `source`'s characters.
unsafe fn can_use_resolved_runs(source: &CFAttributedString, line: &CTLine) -> (bool, CFIndex) {
    const MAX_RUNS: usize = 16;
    let token: *const CFString = ellipsis_key();
    let len = source.length();
    // SAFETY: valid line and source.
    unsafe {
        let runs = line.glyph_runs();
        let count = runs.count();
        if count <= 0 || count as usize > MAX_RUNS {
            return (false, shown_end(line, len));
        }
        let (mut ellipsis, mut shown) = (count, len);
        let mut run_fonts = [std::ptr::null::<CTFont>(); MAX_RUNS];
        let mut n_fonts = 0usize;
        for i in 0..count {
            let run = &*runs.value_at_index(i).cast::<CTRun>();
            let attributes = run.attributes();
            if ellipsis == count && attributes.contains_ptr_key(token.cast()) {
                ellipsis = i;
                shown = run.string_range().location.clamp(0, len);
            }
            let attributes: &CFDictionary<CFString, CFType> = attributes.cast_unchecked();
            if let Some(font) = attributes
                .get(kCTFontAttributeName)
                .and_then(|f| f.downcast::<CTFont>().ok())
            {
                run_fonts[n_fonts] = (&*font) as *const CTFont;
                n_fonts += 1;
            }
        }
        let bounds = line_bounds(line);
        for i in 0..count {
            if i == ellipsis {
                continue;
            }
            let run = &*runs.value_at_index(i).cast::<CTRun>();
            // Only its start is read, which an ellipsis leaves as it is.
            let range = text_range(run.string_range(), len, len);
            if range.length <= 0 {
                continue;
            }
            let Some(src_font) = source
                .attribute(
                    range.location,
                    Some(kCTFontAttributeName),
                    std::ptr::null_mut(),
                )
                .and_then(|f| f.downcast::<CTFont>().ok())
            else {
                return (false, shown);
            };
            let ptr = (&*src_font) as *const CTFont;
            if !run_fonts[..n_fonts].contains(&ptr) {
                let src_metrics = (src_font.ascent(), src_font.descent(), src_font.leading());
                if metrics_reach_past(src_metrics, bounds) {
                    return (false, shown);
                }
            }
        }
        (true, shown)
    }
}

/// How far above and below its baseline a frame sets a line holding the
/// characters of `line` (the ellipsis token's included).
///
/// # Safety
///
/// As [`truncated_line_growth`].
unsafe fn line_slot(source: &CFAttributedString, line: &CTLine) -> LineSlot {
    let string = CFMutableAttributedString::new(None, 0).expect("CFAttributedStringCreateMutable");
    let token: *const CFString = ellipsis_key();
    // SAFETY: valid source and line.
    let (use_resolved, shown) = unsafe { can_use_resolved_runs(source, line) };
    let source_str = source.string();
    let len = source.length();
    // SAFETY: the line's own run array (of CTRuns); ranges within `source`
    // (`text_range`) and appending is at the end.
    unsafe {
        let runs = line.glyph_runs();
        for r in 0..runs.count() {
            let run = &*runs.value_at_index(r).cast::<CTRun>();
            let attributes = run.attributes();
            let range = text_range(run.string_range(), shown, len);
            // A token's run claims the characters it stands for.
            let piece = if attributes.contains_ptr_key(token.cast()) {
                CFAttributedString::new(
                    None,
                    Some(&CFString::from_static_str("\u{2026}")),
                    Some(&attributes),
                )
            } else if use_resolved && let Some(text) = source_str.as_deref() {
                CFString::with_substring(None, Some(text), range)
                    .and_then(|sub| CFAttributedString::new(None, Some(&sub), Some(&attributes)))
            } else {
                CFAttributedString::with_substring(None, Some(source), range)
            };
            if let Some(piece) = piece {
                let end = CFAttributedString::length(&string);
                CFMutableAttributedString::replace_attributed_string(
                    Some(&string),
                    CFRange {
                        location: end,
                        length: 0,
                    },
                    Some(&piece),
                );
            }
        }
    }
    // On one line: the hard breaks it holds become spaces, keeping their
    // attributes.
    let length = CFAttributedString::length(&string);
    let units = CFAttributedString::string(&string).map_or_else(Vec::new, |s| {
        // SAFETY: indices below the string's length.
        (0..length)
            .map(|i| unsafe { s.character_at_index(i) })
            .collect()
    });
    for (i, unit) in units.into_iter().enumerate() {
        if is_hard_break_unit(unit) {
            // SAFETY: a one-unit range within the string.
            unsafe {
                CFMutableAttributedString::replace_string(
                    Some(&string),
                    CFRange {
                        location: i as CFIndex,
                        length: 1,
                    },
                    Some(&CFString::from_static_str(" ")),
                );
            }
        }
    }
    let whole = CFRange {
        location: 0,
        length: 0,
    };
    let attributed: &CFAttributedString = &string;
    // SAFETY: a valid attributed string and whole-string range.
    unsafe {
        let framesetter = CTFramesetter::with_attributed_string(attributed);
        frame_slot(&framesetter, whole)
    }
}

/// CoreText gets a fixed `lineHeight` this much smaller, and the rest of it as
/// space below each line. A line that is exactly as tall by itself (the rounded
/// ascent and descent of the system font at 16/18) it would leave its font's
/// own metrics, whose descent can reach half a point below the line, and drop
/// from the end of a box as tall as the lines. A hair less, and it fits every
/// line to the height.
///
/// Without the space the hair would be room at the end of that box, where
/// CoreText would break one more line, only to drop it.
pub const LINE_HEIGHT_SLACK: CGFloat = 1e-7;

/// How far the ascent of a line in a font of `ascent` and `descent` passes
/// the line's own bottom under a fixed `line_height`: 0 unless the line is
/// much smaller than its font (about three quarters of the system font's
/// size). CoreText centers the font in the line, in whole points.
pub fn line_rise(ascent: f64, descent: f64, line_height: f64) -> f64 {
    let up = (ascent + (line_height - (ascent + descent)) / 2.0).round();
    (up - line_height).max(0.0)
}

/// How many lines a box `height` tall has room for, of at most `max_lines`
/// (0: any number): with a `fixed` line height as many as fit its whole, else
/// one, as their heights are not known. At least one: a box too short for a
/// line still shows its top.
pub fn lines_with_room(height: f64, fixed: Option<f64>, max_lines: u32) -> usize {
    // CoreText lets a line miss 1e-4 points.
    let lines = fixed.map_or(1, |line| ((height + 1e-4) / line) as usize);
    let most = if max_lines > 0 {
        max_lines as usize
    } else {
        usize::MAX
    };
    lines.clamp(1, most)
}

/// Whether `line_height` equals `font`'s natural rounded integer height
/// (`round(ascent) + round(descent)`). When `MinimumLineHeight` equals a
/// font's natural rounded line height, CoreText skips expanding `CTLine`
/// typographic bounds to `line_height`, which can leave a fallback-font last
/// line (such as pure CJK falling back from the system UI font to PingFang)
/// 1–2 pt shorter than `line_height`.
pub fn is_near_natural_line_height(font: &CTFont, line_height: CGFloat) -> bool {
    if line_height <= 0.0 || (line_height - line_height.round()).abs() > 1e-4 {
        return false;
    }
    // SAFETY: `font` is a valid CoreText font reference.
    let natural = unsafe { font.ascent().round() + font.descent().round() };
    (line_height - natural).abs() <= 1e-4
}

/// Top edge (in CoreText's y-up frame coordinates) of each line in a frame
/// of height `height` laid out under `MinimumLineHeight = line_height` and
/// `MaximumLineHeight = max_line_height`.
///
/// When `max_line_height <= line_height`, every non-final line steps by exact
/// `line_height`. When `max_line_height > line_height` (a tall inline
/// attachment raised `MaximumLineHeight`), lines taller than `line_height`
/// step by CoreText's quantized metrics rather than raw `ascent + descent`,
/// so each line's top is derived from CoreText's actual `origins_y` and the
/// lines' ascents and descents in `bounds`.
pub fn fixed_line_tops(
    height: CGFloat,
    line_height: CGFloat,
    max_line_height: CGFloat,
    origins_y: &[CGFloat],
    bounds: &[(CGFloat, CGFloat)],
) -> Vec<CGFloat> {
    let n = origins_y.len().min(bounds.len());
    if n == 0 {
        return Vec::new();
    }
    if max_line_height <= line_height + 1e-4 {
        return (0..n)
            .map(|i| height - i as CGFloat * line_height)
            .collect();
    }
    let mut tops = vec![0.0; n];
    tops[0] = height;
    for i in 1..n {
        let (an, dn) = bounds[i];
        if an + dn >= line_height - 0.01 {
            // Outside the natural-height fast path, CoreText places line `i`'s
            // baseline `round(an)` below its top edge.
            tops[i] = origins_y[i] + an.round();
        } else {
            // Line `i` took the natural-height fast path (integer `line_height`
            // and integer placed ascent), so derive its top from line `i - 1`'s
            // baseline and CoreText's quantized (or clamped) descent.
            let (ap, dp) = bounds[i - 1];
            let prev_top = tops[i - 1];
            if ap + dp < line_height - 0.01 {
                tops[i] = prev_top - line_height;
            } else {
                let up_prev = prev_top - origins_y[i - 1];
                let down_q = dp.round().max(line_height - up_prev);
                let down_c = dp.max(line_height - up_prev);
                let down_prev = if ((ap + dp) - max_line_height).abs() < 1e-2
                    && (ap - up_prev).abs() < 1e-2
                    && (down_c - down_q).abs() > 1e-3
                {
                    // When CoreText clamps line `i - 1` to a fractional
                    // `MaximumLineHeight`, the exact clamped descent leaves
                    // line `i`'s fast-path placed ascent an integer.
                    let delta = origins_y[i - 1] - origins_y[i];
                    let err_q = ((delta - down_q) - (delta - down_q).round()).abs();
                    let err_c = ((delta - down_c) - (delta - down_c).round()).abs();
                    if err_c < err_q { down_c } else { down_q }
                } else {
                    down_q
                };
                tops[i] = origins_y[i - 1] - down_prev;
            }
        }
    }
    tops
}

/// Distance from a line's top to CoreText's placed baseline under a fixed
/// `line_height`. Outside the natural-height fast path, CoreText places the
/// baseline `ascent.round()` below the line's top; when CoreText takes its
/// natural-line-height fast path and leaves raw (or fallback-font) metrics
/// unexpanded, `line_top - origin_y` reflects where CoreText actually placed
/// the baseline so the strut pass does not double-shift the line downward.
pub fn placed_line_ascent(
    ascent: CGFloat,
    descent: CGFloat,
    line_top: CGFloat,
    origin_y: CGFloat,
    line_height: CGFloat,
) -> CGFloat {
    if ascent + descent >= line_height - 0.01 {
        ascent.round()
    } else {
        (line_top - origin_y).max(ascent.round())
    }
}

/// Distance from a line's top to the baseline of a font of `ascent` and
/// `descent` under a fixed `line_height`, on a screen of `scale` device
/// pixels per point, as a browser places it: the font's extents rounded to
/// device pixels, and the half of what the line has left above them rounded
/// down to one (CSS's half-leading in Blink; a font's line gap has no part
/// in it).
///
/// CoreText places it a whole number of points down instead
/// ([`placed_line_ascent`]): 13 for the system font at 12/16, where a
/// browser has 12.5 on a 2x screen, so the text sat low in its line.
pub fn strut_baseline(
    ascent: CGFloat,
    descent: CGFloat,
    line_height: CGFloat,
    scale: CGFloat,
) -> CGFloat {
    let (up, down) = ((ascent * scale).round(), (descent * scale).round());
    // A line height an `f32` left a hair under its device pixel is on it.
    let left = line_height * scale - (up + down) + 1e-3;
    (up + (left / 2.0).floor()) / scale
}

/// The device pixels per point a surface's texts are laid out for
/// ([`strut_baseline`]), shared by its text engine: the main thread follows
/// the surface's screen here before it tells the core, which prepares every
/// text again for a new ratio.
#[derive(Clone)]
pub struct DeviceScale(Arc<AtomicU64>);

impl Default for DeviceScale {
    /// One device pixel per point, as the core starts with.
    fn default() -> Self {
        Self::new(1.0)
    }
}

impl DeviceScale {
    pub fn new(scale: CGFloat) -> Self {
        let shared = Self(Arc::default());
        shared.set(scale);
        shared
    }

    pub fn get(&self) -> CGFloat {
        CGFloat::from_bits(self.0.load(Ordering::Relaxed))
    }

    /// Lays texts out for `scale` from now on. One that is not finite and
    /// positive counts as 1.0, as it does in the core.
    pub fn set(&self, scale: CGFloat) {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        self.0.store(scale.to_bits(), Ordering::Relaxed);
    }
}

/// A line's ascent and descent (`CTLineGetTypographicBounds`).
pub fn line_metrics(line: &CTLine) -> (CGFloat, CGFloat) {
    // SAFETY: a valid line.
    let (ascent, descent, _) = unsafe { line_bounds(line) };
    (ascent, descent)
}

/// The box of a laid out line, as `TextEngine::lines` reports it.
#[derive(Debug, Clone, Copy, Default)]
#[non_exhaustive]
pub struct LineExtent {
    /// How far it reaches above its baseline.
    pub ascent: CGFloat,
    /// How far it reaches below its baseline.
    pub descent: CGFloat,
    /// The space below that which belongs to it: the font's line gap, unless
    /// the line is of a fixed height.
    pub leading: CGFloat,
    pub width: CGFloat,
}

impl LineExtent {
    /// The box of `line` under a fixed `line_height` (0 without one), with its
    /// top `strut_ascent` above the baseline where the line was moved onto its
    /// paragraph's strut.
    pub fn of(line: &CTLine, strut_ascent: Option<CGFloat>, line_height: CGFloat) -> Self {
        let (mut ascent, mut descent, mut leading) = (0.0, 0.0, 0.0);
        // SAFETY: a valid line and out pointers.
        let width = unsafe { line.typographic_bounds(&mut ascent, &mut descent, &mut leading) };
        // CoreText reports the gap, which the paragraph style leaves out.
        if line_height > 0.0 {
            leading = 0.0;
        }
        if let Some(strut) = strut_ascent {
            let total = (ascent + descent).max(line_height);
            ascent = strut;
            descent = (total - strut).max(0.0);
        }
        Self {
            ascent,
            descent,
            leading,
            width,
        }
    }

    pub fn height(&self) -> CGFloat {
        self.ascent + self.descent + self.leading
    }
}

/// Height CoreText omitted from the last line of `frame` (laid out in a
/// box `frame_height` tall, with measured total height `measured_height`)
/// when a fixed `line_height` hit CoreText'''s natural-line-height fast path
/// and the last line fell back to a font with a smaller descent than the base
/// font.
///
/// # Safety
///
/// `frame` must be a live `CTFrame` laid out at `frame_height`.
unsafe fn last_line_height_deficit_in_frame(
    frame: &CTFrame,
    frame_height: CGFloat,
    measured_height: CGFloat,
    line_height: CGFloat,
    max_line_height: CGFloat,
) -> CGFloat {
    // SAFETY: caller guarantees `frame` is a live `CTFrame`.
    unsafe {
        let lines = frame.lines();
        let count = lines.count();
        if count == 0 {
            return 0.0;
        }
        let last = &*lines.value_at_index(count - 1).cast::<CTLine>();
        let (last_a, last_d) = line_metrics(last);
        if last_a + last_d >= line_height - 0.01 {
            return 0.0;
        }
        let mut origins = vec![CGPoint::new(0.0, 0.0); count as usize];
        if let Some(ptr) = NonNull::new(origins.as_mut_ptr()) {
            frame.line_origins(
                CFRange {
                    location: 0,
                    length: 0,
                },
                ptr,
            );
        }
        let origins_y: Vec<CGFloat> = origins.iter().map(|p| p.y).collect();
        let bounds: Vec<_> = (0..count)
            .map(|i| line_metrics(&*lines.value_at_index(i).cast::<CTLine>()))
            .collect();
        let tops = fixed_line_tops(
            frame_height,
            line_height,
            max_line_height,
            &origins_y,
            &bounds,
        );
        let last_top = tops.last().copied().unwrap_or(frame_height);
        ((frame_height - last_top) + line_height - measured_height).max(0.0)
    }
}

/// Height CoreText omitted from the last line when a fixed `line_height` hit
/// its natural-line-height fast path and the last line fell back to a font
/// with a smaller descent than the base font.
///
/// When `measured_frame` is `Some((frame, frame_height))`, inspects that
/// already-typeset `CTFrame` directly without building another frame. Falls
/// back to building a `CTFrame` from `framesetter` only when no measuring
/// frame was built (for example, `numberOfLines`-truncated text).
///
/// # Safety
///
/// `framesetter` must be valid, `range` must lie within its string, and any
/// `measured_frame` must be a live `CTFrame` laid out at `frame_height`.
#[allow(clippy::too_many_arguments)]
pub unsafe fn measure_last_line_deficit(
    framesetter: &CTFramesetter,
    measured_frame: Option<(&CTFrame, CGFloat)>,
    range: CFRange,
    width: CGFloat,
    size: CGSize,
    line_height: CGFloat,
    max_line_height: CGFloat,
) -> CGFloat {
    if line_height <= 0.0 || size.height <= 0.0 {
        return 0.0;
    }
    if size.height < line_height {
        return line_height - size.height;
    }
    if let Some((frame, frame_height)) = measured_frame {
        // SAFETY: caller guarantees `frame` is a live `CTFrame` at `frame_height`.
        return unsafe {
            last_line_height_deficit_in_frame(
                frame,
                frame_height,
                size.height,
                line_height,
                max_line_height,
            )
        };
    }
    let frame_width = if width.is_finite() && width > 0.0 && width <= 1.0e6 {
        width
    } else {
        size.width.ceil() + 1.0
    };
    if frame_width <= 0.0 {
        return 0.0;
    }
    let rect = CGRect::new(
        CGPoint::new(0.0, 0.0),
        CGSize::new(frame_width, size.height),
    );
    // SAFETY: caller guarantees `framesetter` and `range` are valid; `rect`
    // has positive finite dimensions.
    unsafe {
        let path = CGPath::with_rect(rect, std::ptr::null());
        let frame = framesetter.frame(range, &path, None);
        last_line_height_deficit_in_frame(
            &frame,
            size.height,
            size.height,
            line_height,
            max_line_height,
        )
    }
}

/// Convenience wrapper for callers without a pre-built measuring `CTFrame`.
///
/// # Safety
///
/// `framesetter` must be valid and `range` must lie within its string.
pub unsafe fn last_line_height_deficit(
    framesetter: &CTFramesetter,
    range: CFRange,
    width: CGFloat,
    height: CGFloat,
    line_height: CGFloat,
    max_line_height: CGFloat,
) -> CGFloat {
    if width <= 0.0 {
        return 0.0;
    }
    // SAFETY: caller guarantees `framesetter` and `range` are valid.
    unsafe {
        measure_last_line_deficit(
            framesetter,
            None,
            range,
            width,
            CGSize::new(width, height),
            line_height,
            max_line_height,
        )
    }
}

/// The UTF-16 ranges of `text` to give `kCTLanguageAttributeName` for a
/// text in `language` (a BCP 47 language subtag).
///
/// The attribute picks the Han glyph variants, the CJK punctuation forms
/// and the kana line breaking rules, but it costs: CoreText opens a new ICU
/// line break iterator (`ubrk_open`) for every line it breaks in attributed
/// characters, where unattributed ones share a cached iterator, which made
/// re-wrapping 40 paragraphs 5 times slower. So the characters of the CJK
/// scripts get it, with the punctuation, symbols and spaces next to them.
/// These ranges stop at hard breaks: CoreText can otherwise put several
/// consecutive breaks on one line.
/// Latin and the other scripts are left without it in English, Chinese,
/// Japanese and Korean, whose rules for them are the default ones. Other
/// languages tag the whole text: their Latin, Cyrillic and other letters
/// can change with the language (Turkish `fi`, Serbian `б`, Romanian `ș`,
/// Urdu digits).
pub fn language_ranges(text: &str, language: &str) -> Vec<std::ops::Range<usize>> {
    #[derive(Clone, Copy, PartialEq)]
    enum Class {
        Cjk,
        Other,
        // Punctuation, symbols and spaces: with the CJK text next to them.
        Neutral,
    }
    let len: usize = text.chars().map(char::len_utf16).sum();
    if !matches!(language, "en" | "zh" | "ja" | "ko") {
        return if len == 0 {
            Vec::new()
        } else {
            std::iter::once(0..len).collect()
        };
    }
    // Punctuation CJK fonts draw in their own forms (full-width quotes, the
    // centred ellipsis): tagged throughout a text with CJK in it, so the two
    // quotes of a pair match even around a Latin word.
    let cjk_text = text.chars().any(is_cjk);
    // (start, end, class) runs; marks join the run before them.
    let mut runs: Vec<(usize, usize, Class)> = Vec::new();
    let mut at = 0;
    for c in text.chars() {
        let end = at + c.len_utf16();
        let class = if is_cjk(c) || (cjk_text && is_cjk_form_punctuation(c)) {
            Class::Cjk
        } else if is_mark(c) {
            runs.last().map_or(Class::Neutral, |r| r.2)
        } else if c.is_alphabetic()
            || c.is_ascii_digit()
            || matches!(
                c,
                '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}'
            )
        {
            Class::Other
        } else if may_be_mark(c) && mark_set().is_long_character_member(c.into()) {
            // The marks of other scripts that are not letters: a Thai tone
            // mark, a virama. CoreText misreports the characters of a cut
            // line's runs where an attribute starts inside a Thai cluster.
            runs.last().map_or(Class::Neutral, |r| r.2)
        } else {
            Class::Neutral
        };
        match runs.last_mut() {
            Some(last) if last.2 == class => last.1 = end,
            _ => runs.push((at, end, class)),
        }
        at = end;
    }
    let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
    for (i, &(start, end, class)) in runs.iter().enumerate() {
        let tagged = match class {
            Class::Cjk => true,
            Class::Other => false,
            Class::Neutral => {
                // Runs alternate classes, so a neutral run's neighbours are not neutral.
                (i > 0 && runs[i - 1].2 == Class::Cjk)
                    || runs.get(i + 1).is_some_and(|r| r.2 == Class::Cjk)
            }
        };
        if !tagged {
            continue;
        }
        match ranges.last_mut() {
            Some(last) if last.end == start => last.end = end,
            _ => ranges.push(start..end),
        }
    }
    ranges
}

/// The `kCTKernAttributeName` to give a whole text in `language` (a BCP 47
/// language subtag), so that CoreText adds no space between its CJK and
/// Latin characters; `None` where it adds none, or where the language has
/// one.
///
/// Chinese and Japanese have that space, English and Korean do not, and
/// text without the language attribute ([`language_ranges`] leaves Latin
/// text without) follows the user's languages: an English text got the space
/// on one side of a word only (`测120hz的`) or inside a word (`中 hz`).
///
/// CoreText adds no space next to a character with a kern. One too small to
/// move a glyph keeps the font's kerning and ligatures (zero turns the
/// kerning off), and costs no line break iterator, as the language would.
/// Arabic letters join and stretch differently with any kern: a text with
/// some goes without.
///
/// `ranges` are the text's [`language_ranges`] and `length` its length in
/// UTF-16 units: they tell most texts that need no kern without a look at
/// the characters.
pub fn cjk_latin_kern(
    text: &str,
    language: &str,
    ranges: &[std::ops::Range<usize>],
    length: usize,
) -> Option<CGFloat> {
    kern_beside(text, language, ranges, length, user_languages_space_cjk)
}

/// Too small to move a glyph, even at the end of a long line.
const NO_SPACE_KERN: CGFloat = 1e-9;

/// [`cjk_latin_kern`] where `spaced` tells whether the user's languages have
/// a space between CJK and Latin text.
fn kern_beside(
    text: &str,
    language: &str,
    ranges: &[std::ops::Range<usize>],
    length: usize,
    spaced: impl FnOnce() -> bool,
) -> Option<CGFloat> {
    // No range: no CJK characters.
    if !matches!(language, "en" | "ko") || ranges.is_empty() {
        return None;
    }
    // Every character has the language, whose own rules then hold.
    let untagged = length.saturating_sub(ranges.iter().map(|range| range.len()).sum());
    if untagged == 0 {
        return None;
    }
    // Line breaks never have it. They matter only after fullwidth
    // punctuation at the start of the text, which CoreText adjusts to them.
    let breaks = || text.bytes().filter(|b| matches!(b, b'\n' | b'\r')).count();
    if text.starts_with(char::is_alphanumeric) && untagged == breaks() {
        return None;
    }
    // Before the characters: without the space there is nothing to look for.
    if !spaced() {
        return None;
    }
    let mut other = false;
    for c in text.chars() {
        // Han and ASCII first: most of a mixed text.
        if matches!(c, '\u{4E00}'..='\u{9FFF}') {
            continue;
        }
        if c.is_ascii() {
            other |= !c.is_ascii_whitespace();
        } else if is_arabic(c) {
            return None;
        } else {
            other |= !c.is_whitespace() && !is_cjk(c) && !is_cjk_form_punctuation(c);
        }
    }
    other.then_some(NO_SPACE_KERN)
}

/// The Arabic script's blocks.
fn is_arabic(c: char) -> bool {
    matches!(c as u32,
        0x0600..=0x06FF
        | 0x0750..=0x077F
        | 0x0870..=0x08FF
        | 0xFB50..=0xFDFF
        | 0xFE70..=0xFEFE
        | 0x10EC0..=0x10EFF
        | 0x1EE00..=0x1EEFF
    )
}

/// Whether CoreText adds a space between CJK and Latin text without the
/// language attribute: it follows the user's languages, which CoreText reads
/// once per process.
fn user_languages_space_cjk() -> bool {
    static SPACED: OnceLock<bool> = OnceLock::new();
    *SPACED.get_or_init(|| {
        // English has none.
        let width = |tagged: Option<std::ops::Range<usize>>| {
            let string = in_system_font("中a", "en", tagged.as_slice(), None);
            // SAFETY: a valid attributed string.
            let line = unsafe { CTLine::with_attributed_string(&string) };
            line_width(&line)
        };
        width(None) - width(Some(0..2)) > 0.01
    })
}

/// `text` in the system font, with `language` on `ranges` and `kern` on all
/// of it.
fn in_system_font(
    text: &str,
    language: &str,
    ranges: &[std::ops::Range<usize>],
    kern: Option<CGFloat>,
) -> CFRetained<CFMutableAttributedString> {
    let string = CFMutableAttributedString::new(None, 0).expect("CFAttributedStringCreateMutable");
    let set = |range: &std::ops::Range<usize>, key: &CFString, value: &CFType| {
        let range = CFRange {
            location: range.start as CFIndex,
            length: range.len() as CFIndex,
        };
        // SAFETY: the ranges are within the string, the values have the
        // types CoreText documents for their keys.
        unsafe {
            CFMutableAttributedString::set_attribute(Some(&string), range, Some(key), Some(value));
        }
    };
    let start = CFRange {
        location: 0,
        length: 0,
    };
    // SAFETY: an empty range at the start of the string.
    unsafe {
        CFMutableAttributedString::replace_string(
            Some(&string),
            start,
            Some(&CFString::from_str(text)),
        );
    }
    let whole = 0..text.encode_utf16().count();
    // SAFETY: no language is allowed.
    let font = unsafe { CTFont::new_ui_font_for_language(CTFontUIFontType::System, 14.0, None) };
    if let Some(font) = font {
        // SAFETY: an immutable CoreText constant (here and below).
        set(&whole, unsafe { kCTFontAttributeName }, font.as_ref());
    }
    let language = CFString::from_str(language);
    for range in ranges {
        set(
            range,
            unsafe { kCTLanguageAttributeName },
            language.as_ref(),
        );
    }
    if let Some(kern) = kern {
        let kern = CFNumber::new_cgfloat(kern);
        set(&whole, unsafe { kCTKernAttributeName }, kern.as_ref());
    }
    string
}

/// Characters of the scripts whose glyphs or line breaking follow the
/// language: Han, kana, Hangul and Bopomofo, with the CJK punctuation,
/// fullwidth forms and the ideographic variation selectors.
fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x11FF // Hangul Jamo
        | 0x2150..=0x218F // number forms (Ⅳ, ⅓): from the CJK fallback font
        | 0x2460..=0x24FF // enclosed alphanumerics (①)
        | 0x2500..=0x259F // box drawing and blocks
        | 0x2E80..=0x2FDF // CJK radicals, Kangxi radicals
        | 0x2FF0..=0x303F // ideographic description, CJK symbols and punctuation
        | 0x3040..=0x33FF // kana, Bopomofo, Hangul compatibility, Kanbun, strokes, enclosed, compatibility
        | 0x3400..=0x4DBF // Han extension A
        | 0x4E00..=0x9FFF // Han
        | 0xA960..=0xA97F // Hangul Jamo extended A
        | 0xAC00..=0xD7FF // Hangul syllables, Jamo extended B
        | 0xF900..=0xFAFF // Han compatibility
        | 0xFE10..=0xFE1F // vertical forms
        | 0xFE30..=0xFE4F // CJK compatibility forms
        | 0xFF00..=0xFFEF // halfwidth and fullwidth forms
        | 0x1AFF0..=0x1AFFF // kana extended B
        | 0x1B000..=0x1B16F // kana supplement and extended
        | 0x1F200..=0x1F2FF // enclosed ideographic supplement
        | 0x20000..=0x3FFFF // Han supplementary planes
        | 0xE0100..=0xE01EF // ideographic variation selectors
    )
}

/// Punctuation whose glyph a CJK font draws differently from a Latin one:
/// quotes, dashes, the ellipsis and the middle dot.
fn is_cjk_form_punctuation(c: char) -> bool {
    matches!(c as u32,
        0x00B7 | 0x2014..=0x2016 | 0x2018..=0x201F | 0x2025..=0x2027 | 0x2030 | 0x2032..=0x2033 | 0x203B
    )
}

/// Whether the system's set of marks is worth asking about `c`: no mark is in
/// Latin text, nor among the punctuation, symbols and emoji (but for those
/// [`is_mark`] has).
fn may_be_mark(c: char) -> bool {
    !matches!(c as u32, 0..=0x02FF | 0x2000..=0x2BFF | 0x1F000..=0x1FAFF)
}

/// Combining marks, variation selectors and joiners: they shape with the
/// character before them, so they share its attribute.
fn is_mark(c: char) -> bool {
    matches!(c as u32,
        0x0300..=0x036F
        | 0x1AB0..=0x1AFF
        | 0x1DC0..=0x1DFF
        | 0x200C..=0x200D
        | 0x20D0..=0x20FF
        | 0xFE00..=0xFE0F
        | 0xFE20..=0xFE2F
    )
}

#[cfg(test)]
mod tests {
    use std::{ffi::c_void, ptr::NonNull};

    use objc2_core_foundation::{
        CFIndex, CFMutableAttributedString, CFRange, CFRetained, CFString,
    };
    use objc2_core_text::{
        CTFont, CTLine, CTRun, CTRunDelegate, CTRunDelegateCallbacks, kCTFontAttributeName,
        kCTRunDelegateCurrentVersion,
    };

    use super::*;

    /// A default underline sits where the browser puts it (a 1 pt line
    /// whose top is 1 pt below the baseline at 16 pt, whatever the font)
    /// and breaks where the descenders of `g` and `y` cross it, as
    /// CoreText's own and browsers' do; under `x` it runs whole.
    #[test]
    fn an_underline_breaks_around_the_descenders() {
        for family in ["Helvetica", "PingFang SC", "Times New Roman"] {
            let name = CFString::from_str(family);
            // SAFETY: a font by name; no matrix.
            let font = unsafe { CTFont::with_name(&name, 16.0, std::ptr::null()) };
            let thickness = underline_thickness(&font);
            let own = underline_below(&font, thickness);
            assert_eq!((own, thickness), (1.5, 1.0), "{family}");
            let line = |text: &str| {
                let text = CFString::from_str(text);
                let attributes = CFDictionary::<CFString, CFType>::from_slices(
                    // SAFETY: a static CoreText key.
                    &[unsafe { kCTFontAttributeName }],
                    &[font.as_ref()],
                );
                // SAFETY: a fresh string with a font attribute.
                let string = unsafe {
                    CFAttributedString::new(None, Some(&text), Some(attributes.as_opaque()))
                }
                .unwrap();
                // SAFETY: as above.
                unsafe { CTLine::with_attributed_string(&string) }
            };
            let gaps = ink_gaps(&line("xgx"), own, thickness);
            assert_eq!(gaps.len(), 1, "{family}: {gaps:?}");
            let (l, r) = gaps[0];
            assert!(l > 0.0 && r > l, "{family}: {gaps:?}");
            assert!(
                ink_gaps(&line("xxx"), own, thickness).is_empty(),
                "{family}"
            );
            // Measured once, then cached.
            assert_eq!(ink_gaps(&line("xgx"), own, thickness), gaps);
        }
        let name = CFString::from_static_str("Apple Color Emoji");
        // SAFETY: as above.
        let emoji = unsafe { CTFont::with_name(&name, 16.0, std::ptr::null()) };
        assert_eq!(underline_below(&emoji, 1.0), 1.5);
    }

    /// `中文 gypsy` in the system font: CoreText draws `中文` in a fallback font
    /// whose own position (`underlinePosition`) sits elsewhere; the
    /// underlined runs share the browser's one line, which does not depend
    /// on the font.
    #[test]
    fn fallback_runs_share_one_underline() {
        let text = "中文 gypsy";
        let attr = CFMutableAttributedString::new(None, 0).expect("CFMutableAttributedString::new");
        let s = Some(&*attr);
        let content = CFString::from_str(text);
        let whole = CFRange {
            location: 0,
            length: 0,
        };
        // SAFETY: valid mutable attributed string and whole range.
        unsafe { CFMutableAttributedString::replace_string(s, whole, Some(&content)) };
        let range = CFRange {
            location: 0,
            length: text.encode_utf16().count() as CFIndex,
        };
        // The system font, which leaves room in English.
        let name = CFString::from_static_str(".AppleSystemUIFont");
        // SAFETY: a font by name; no matrix.
        let font = unsafe { CTFont::with_name(&name, 20.0, std::ptr::null()) };
        let yes = objc2_core_foundation::CFBoolean::new(true);
        // SAFETY: valid range and attribute values.
        unsafe {
            CFMutableAttributedString::set_attribute(
                s,
                range,
                Some(kCTFontAttributeName),
                Some(font.as_ref()),
            );
            CFMutableAttributedString::set_attribute(
                s,
                range,
                Some(underline_key()),
                Some(yes.as_ref()),
            );
        }
        // SAFETY: `attr` is a valid CFAttributedString.
        let line = unsafe { CTLine::with_attributed_string(&attr) };
        // SAFETY: the line's own runs.
        let fonts: Vec<CFRetained<CTFont>> = unsafe {
            let runs = line.glyph_runs();
            (0..runs.count())
                .map(|i| {
                    let run = &*runs.value_at_index(i).cast::<CTRun>();
                    let attributes = run.attributes();
                    let attributes: &CFDictionary<CFString, CFType> = attributes.cast_unchecked();
                    attributes
                        .get(kCTFontAttributeName)
                        .and_then(|f| f.downcast::<CTFont>().ok())
                        .expect("a run's font")
                })
                .collect()
        };
        assert!(fonts.len() >= 2, "a fallback run");
        let underlines = line_underlines(&line);
        assert_eq!(underlines.len(), fonts.len());
        let first = underlines[0].expect("underlined");
        for (u, font) in underlines.iter().zip(&fonts) {
            let u = u.expect("underlined");
            assert_eq!((u.below, u.thickness), (first.below, first.thickness));
            let own = underline_thickness(font);
            assert!(u.thickness >= own);
            assert_eq!(u.below, underline_below(font, own));
        }
        assert_eq!(line_underline_reach(&line), first.reach());
    }

    fn test_font() -> CFRetained<CTFont> {
        let name = CFString::from_static_str("Helvetica");
        // SAFETY: valid font name and positive size.
        unsafe { CTFont::with_name(&name, 16.0, std::ptr::null()) }
    }

    fn make_line(text: &str) -> CFRetained<CTLine> {
        let attr = CFMutableAttributedString::new(None, 0).expect("CFMutableAttributedString::new");
        let whole = CFRange {
            location: 0,
            length: 0,
        };
        let s = Some(&*attr);
        let content = CFString::from_str(text);
        // SAFETY: valid mutable attributed string and whole range.
        unsafe { CFMutableAttributedString::replace_string(s, whole, Some(&content)) };
        let len = text.encode_utf16().count() as CFIndex;
        let range = CFRange {
            location: 0,
            length: len,
        };
        let font = test_font();
        // SAFETY: valid range and CTFont attribute value.
        unsafe {
            CFMutableAttributedString::set_attribute(
                s,
                range,
                Some(kCTFontAttributeName),
                Some(font.as_ref()),
            );
        }
        // SAFETY: `attr` is a valid CFAttributedString.
        unsafe { CTLine::with_attributed_string(&attr) }
    }

    #[test]
    fn natural_rtl_follows_uax9_p2_p3_per_paragraph() {
        assert!(!natural_rtl_at("Hello world", 0));
        assert!(natural_rtl_at("مرحبا بالعالم", 0));
        assert!(natural_rtl_at("שלום", 0));
        assert!(natural_rtl_at("123 ! مرحبا", 0));
        // Isolates are skipped when determining paragraph direction (UAX #9 P2).
        assert!(natural_rtl_at("\u{2067}Hello\u{2069} مرحبا", 0));
        assert!(!natural_rtl_at("\u{2067}مرحبا\u{2069} Hello", 0));
        // Multi-paragraph strings resolve each paragraph independently.
        let two = "Hello\nمرحبا";
        assert!(!natural_rtl_at(two, 0));
        assert!(natural_rtl_at(two, 6));
        let crlf = "Hello\r\nمرحبا";
        assert!(!natural_rtl_at(crlf, 0));
        assert!(natural_rtl_at(crlf, 7));
        // Soft line break (U+2028) stays in the same paragraph; U+2029 starts a new one.
        assert!(!natural_rtl_at("Hello\u{2028}مرحبا", 6));
        assert!(natural_rtl_at("Hello\u{2029}مرحبا", 6));
        // No strong characters defaults to LTR.
        assert!(!natural_rtl_at("12345...", 0));
    }

    #[test]
    fn run_visual_span_uses_leftmost_glyph_for_rtl_runs_and_detects_delegates() {
        let line = make_line("مرحبا بالعالم");
        // SAFETY: valid line and glyph runs array.
        let runs = unsafe { line.glyph_runs() };
        assert!(runs.count() >= 1);
        let mut rtl_runs = 0;
        let mut positions = Vec::new();
        for i in 0..runs.count() {
            // SAFETY: `i` is within bounds.
            let run = unsafe { &*runs.value_at_index(i).cast::<CTRun>() };
            // SAFETY: valid run.
            assert!(!unsafe { is_attachment_run(run) });
            // SAFETY: valid run.
            let (left, width) = unsafe {
                run_visual_span(
                    run,
                    CFRange {
                        location: 0,
                        length: 0,
                    },
                    &mut positions,
                )
            }
            .expect("non-empty run span");
            assert!(width > 0.0, "expected positive width, got {width}");
            // SAFETY: valid run.
            let is_rtl =
                unsafe { run.status() }.contains(objc2_core_text::CTRunStatus::RightToLeft);
            if is_rtl {
                rtl_runs += 1;
                // CoreText places `run.string_range().location` at the *right* edge of an RTL run;
                // `run_visual_span` must return its visual left edge so decorations stay over glyphs.
                // SAFETY: valid run and line.
                let run_start = unsafe { run.string_range().location };
                // SAFETY: valid line and string index.
                let start_x =
                    unsafe { line.offset_for_string_index(run_start, std::ptr::null_mut()) };
                assert!(
                    (start_x - (left + width)).abs() < 1.0,
                    "run_start ({run_start}) sits at the right edge of RTL run {i}: start_x={start_x}, span=({left}, {width})"
                );
            }
        }
        assert!(rtl_runs >= 1, "expected at least one RTL run");

        // Attachment delegate run is recognized by `is_attachment_run`.
        unsafe extern "C-unwind" fn get_zero(_: NonNull<c_void>) -> CGFloat {
            12.0
        }
        static CALLBACKS: CTRunDelegateCallbacks = CTRunDelegateCallbacks {
            version: kCTRunDelegateCurrentVersion as CFIndex,
            dealloc: None,
            getAscent: Some(get_zero),
            getDescent: Some(get_zero),
            getWidth: Some(get_zero),
        };
        // SAFETY: static callbacks, dangling sentinel pointer never dereferenced.
        let delegate =
            unsafe { CTRunDelegate::new(NonNull::from(&CALLBACKS), std::ptr::dangling_mut()) }
                .expect("CTRunDelegate");
        let attr = CFMutableAttributedString::new(None, 0).expect("CFMutableAttributedString::new");
        let content = CFString::from_static_str("\u{fffc}");
        let s = Some(&*attr);
        // SAFETY: valid attributed string and range.
        unsafe {
            CFMutableAttributedString::replace_string(
                s,
                CFRange {
                    location: 0,
                    length: 0,
                },
                Some(&content),
            );
            CFMutableAttributedString::set_attribute(
                s,
                CFRange {
                    location: 0,
                    length: 1,
                },
                Some(kCTRunDelegateAttributeName),
                Some(delegate.as_ref()),
            );
        }
        // SAFETY: valid attributed string.
        let attach_line = unsafe { CTLine::with_attributed_string(&attr) };
        // SAFETY: valid line.
        let attach_runs = unsafe { attach_line.glyph_runs() };
        assert_eq!(attach_runs.count(), 1);
        // SAFETY: index 0 is within bounds.
        let attach_run = unsafe { &*attach_runs.value_at_index(0).cast::<CTRun>() };
        // SAFETY: valid run.
        assert!(unsafe { is_attachment_run(attach_run) });
        // The delegate's token must use the actual line, not the font metrics.
        let than = make_line("H");
        // SAFETY: valid lines and the attachment is at index zero.
        unsafe {
            let token = ellipsis_token(&attr, 0);
            assert_eq!(
                ellipsis_reaching_past(&attr, 0, true, &than).is_some(),
                reaches_past(&token, &than)
            );
        }
    }

    fn attributed(text: &str) -> CFRetained<CFMutableAttributedString> {
        let attr = CFMutableAttributedString::new(None, 0).expect("CFMutableAttributedString::new");
        let content = CFString::from_str(text);
        // SAFETY: valid mutable attributed string and whole range.
        unsafe {
            CFMutableAttributedString::replace_string(
                Some(&*attr),
                CFRange {
                    location: 0,
                    length: 0,
                },
                Some(&content),
            );
            CFMutableAttributedString::set_attribute(
                Some(&*attr),
                CFRange {
                    location: 0,
                    length: text.encode_utf16().count() as CFIndex,
                },
                Some(kCTFontAttributeName),
                Some(test_font().as_ref()),
            );
        }
        attr
    }

    /// An end ellipsis follows no whitespace on every backend (#4681).
    /// CoreText is where the other backends' rule comes from: its end
    /// truncation never ends a line after whitespace, so the macOS and iOS
    /// engines, which truncate with it, need no cut of their own. This holds
    /// them to it, at every width.
    #[test]
    fn an_end_truncation_follows_no_whitespace() {
        let source = "Cache layer for the catalogue service and the details of it";
        let units: Vec<u16> = source.encode_utf16().collect();
        let attr = attributed(source);
        let token = attributed("\u{2026}");
        // SAFETY: a valid range and CFNumber value.
        unsafe {
            CFMutableAttributedString::set_attribute(
                Some(&*token),
                CFRange {
                    location: 0,
                    length: 1,
                },
                Some(ellipsis_key()),
                Some(objc2_core_foundation::CFNumber::new_i32(1).as_ref()),
            );
        }
        // SAFETY: valid attributed strings.
        let (rest, token) = unsafe {
            (
                CTLine::with_attributed_string(&attr),
                CTLine::with_attributed_string(&token),
            )
        };
        let key: *const CFString = ellipsis_key();
        let (mut at_word_end, mut inside) = (0, 0);
        for quarter in 80..1200 {
            let width = quarter as f64 / 4.0;
            // SAFETY: valid lines. Too narrow for the token: no line.
            let Some(shown) = (unsafe {
                rest.truncated_line(
                    width,
                    objc2_core_text::CTLineTruncationType::End,
                    Some(&token),
                )
            }) else {
                continue;
            };
            // Where the text shown ends: the token's run is the ellipsis.
            let mut cut = None;
            // SAFETY: the line's own run array (of CTRuns).
            unsafe {
                let runs = shown.glyph_runs();
                for r in 0..runs.count() {
                    let run = &*runs.value_at_index(r).cast::<CTRun>();
                    if !run.attributes().contains_ptr_key(key.cast()) {
                        let range = run.string_range();
                        cut = cut.max(Some(range.location + range.length));
                    }
                }
            }
            let Some(cut) = cut.filter(|&c| (c as usize) < units.len()) else {
                // It fits.
                continue;
            };
            let space = |i: usize| char::from_u32(units[i].into()).is_some_and(char::is_whitespace);
            assert!(
                !space(cut as usize - 1),
                "{width}pt: the ellipsis follows a space, at {cut}"
            );
            if space(cut as usize) {
                at_word_end += 1;
            } else {
                inside += 1;
            }
        }
        assert!(
            at_word_end >= 20 && inside >= 20,
            "{at_word_end} cuts at a word's end, {inside} inside one: the widths prove nothing"
        );
    }

    /// A line cut after a fullwidth mark, or of a text that ends in
    /// whitespace, is not drawn past its width, and still shows every
    /// character that fits.
    #[test]
    fn a_line_cut_after_a_fullwidth_mark_fits_its_width() {
        use objc2_core_text::{CTLineTruncationType, CTTypesetter};

        // A text on one line, and what it takes to cut it.
        type Rest = (CFRetained<CTTypesetter>, CFRetained<CTLine>, CFIndex);

        // In Chinese whatever the machine's language is: the marks are as
        // wide everywhere in an English text.
        let chinese = CFString::from_static_str("zh-Hans");
        let source = |text: &str| {
            let attr = attributed(text);
            let whole = CFRange {
                location: 0,
                length: attr.length(),
            };
            // SAFETY: valid attributed string and range; a font and a
            // language for their keys.
            unsafe {
                let s = Some(&*attr);
                let font = system_font();
                for (key, value) in [
                    (kCTFontAttributeName, font.as_ref()),
                    (kCTLanguageAttributeName, chinese.as_ref()),
                ] {
                    CFMutableAttributedString::set_attribute(s, whole, Some(key), Some(value));
                }
            }
            attr
        };
        let rest = |text: &str| -> Rest {
            // SAFETY: valid attributed string; an empty range is all of it.
            unsafe {
                let typesetter = CTTypesetter::with_attributed_string(&source(text));
                let line = typesetter.line(CFRange {
                    location: 0,
                    length: 0,
                });
                (typesetter, line, trailing_whitespace(text))
            }
        };
        let token = rest("\u{2026}").1;
        let cut = |(typesetter, line, trailing): &Rest, width, kind| {
            truncated_rest(typesetter, line, *trailing, width, kind, &token).map(|cut| cut.0)
        };
        // SAFETY: valid line.
        let glyphs = |line: &CTLine| unsafe { line.glyph_count() };
        let text = "收到，谢谢。你的帮助：我们明天见！";
        let lines = ["", " ", "  ", "\n"].map(|end| rest(&format!("{text}{end}")));
        for kind in [
            CTLineTruncationType::End,
            CTLineTruncationType::Start,
            CTLineTruncationType::Middle,
        ] {
            for quarter in 60..1000 {
                let width = f64::from(quarter) / 4.0;
                let shown = lines.each_ref().map(|line| cut(line, width, kind));
                for shown in shown.iter().flatten() {
                    let drawn = trimmed_line_width(shown);
                    assert!(drawn <= width + 0.01, "{kind:?}: {drawn}pt in {width}pt");
                }
                let [plain, ended @ ..] = shown.map(|line| line.map(|l| glyphs(&l)));
                if kind == CTLineTruncationType::End && plain != Some(glyphs(&lines[0].1)) {
                    // What ends the text changes nothing of the cut.
                    assert_eq!(ended, [plain; 3], "{width}pt");
                }
            }
        }
        // Without room for the whole mark, the two characters before it stay.
        let without_mark = trimmed_line_width(&rest("收到\u{2026}").1);
        let with_mark = trimmed_line_width(&rest("收到，\u{2026}").1);
        for (width, count) in [(without_mark, 3), (with_mark - 0.25, 3), (with_mark, 4)] {
            let shown = cut(&lines[0], width + 0.01, CTLineTruncationType::End)
                .expect("wider than the token");
            assert_eq!(glyphs(&shown), count, "{width}pt");
        }
    }

    #[test]
    fn truncated_line_x_aligns_rtl_and_clip_overflow() {
        let short = make_line("مرحبا");
        // SAFETY: valid line.
        let short_w = unsafe {
            short.typographic_bounds(
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        let box_w = 240.0;
        // SAFETY: valid line.
        let x_auto = unsafe { truncated_line_x(&short, TextAlign::Auto, false, true, box_w) };
        let x_justify = unsafe { truncated_line_x(&short, TextAlign::Justify, false, true, box_w) };
        assert!((x_auto - (box_w - short_w)).abs() < 0.1, "x_auto={x_auto}");
        assert!(
            (x_justify - (box_w - short_w)).abs() < 0.1,
            "x_justify={x_justify}"
        );
        // `EllipsizeMode::Clip` line wider than the box keeps inline-start at `box_w` for RTL
        // and at `0` for LTR.
        let long_rtl = make_line("مرحبا بالعالم الجميل جدا");
        let long_ltr = make_line("Hello wonderful world of native shell");
        let narrow = 40.0;
        // SAFETY: valid lines.
        let rtl_clip_x =
            unsafe { truncated_line_x(&long_rtl, TextAlign::Auto, false, true, narrow) };
        let rtl_w = unsafe {
            long_rtl.typographic_bounds(
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        let ltr_clip_x =
            unsafe { truncated_line_x(&long_ltr, TextAlign::Auto, false, false, narrow) };
        assert!((rtl_clip_x + rtl_w - narrow).abs() < 0.1, "{rtl_clip_x}");
        assert!(ltr_clip_x.abs() < 0.01, "{ltr_clip_x}");
    }

    /// The system font (SF, with an italic face) at 16 pt.
    fn system_font() -> CFRetained<CTFont> {
        // SAFETY: a UI font type and a positive size.
        unsafe {
            CTFont::new_ui_font_for_language(objc2_core_text::CTFontUIFontType::System, 16.0, None)
        }
        .expect("the system font")
    }

    /// PingFang SC, a CJK font without an italic face, at 16 pt.
    fn ping_fang() -> CFRetained<CTFont> {
        let name = CFString::from_static_str("PingFangSC-Regular");
        // SAFETY: valid font name and positive size.
        unsafe { CTFont::with_name(&name, 16.0, std::ptr::null()) }
    }

    fn lean() -> CGFloat {
        OBLIQUE_ANGLE.to_radians().tan()
    }

    /// `text` set in `font` throughout, as an italic span is.
    fn set_in(text: &str, font: &CTFont) -> (CFRetained<CFMutableAttributedString>, CFRange) {
        let attr = CFMutableAttributedString::new(None, 0).expect("CFMutableAttributedString::new");
        let s = Some(&*attr);
        let range = CFRange {
            location: 0,
            length: text.encode_utf16().count() as CFIndex,
        };
        // SAFETY: a valid mutable attributed string; the range covers it;
        // a CTFont for the font key.
        unsafe {
            CFMutableAttributedString::replace_string(
                s,
                CFRange {
                    location: 0,
                    length: 0,
                },
                Some(&CFString::from_str(text)),
            );
            CFMutableAttributedString::set_attribute(
                s,
                range,
                Some(kCTFontAttributeName),
                Some(font.as_ref()),
            );
        }
        (attr, range)
    }

    /// Adwaita Sans (OFL), subset to H with the wght and opsz axes, as
    /// used by the web backend's variable font registration test.
    fn named_variable_font() -> CFRetained<CTFont> {
        use objc2_core_foundation::CFData;
        use objc2_core_graphics::{CGDataProvider, CGFont};
        let data = CFData::from_bytes(include_bytes!(
            "../../nsh-platform-web/tests/fonts/AdwaitaSans-Var-Subset.ttf"
        ));
        let provider = CGDataProvider::with_cf_data(Some(&data)).unwrap();
        let font = CGFont::with_data_provider(&provider).unwrap();
        // SAFETY: a valid font, size and null matrix.
        unsafe { CTFont::with_graphics_font(&font, 16.0, std::ptr::null(), None) }
    }

    fn weight_coordinate(font: &CTFont) -> CGFloat {
        use objc2_core_foundation::CFNumber;
        // SAFETY: a valid variable font; variation dictionaries have
        // numeric axis tags as keys and numeric coordinates as values.
        unsafe {
            let variation = font.variation().expect("variation");
            let coordinates: &CFDictionary<CFNumber, CFNumber> = variation.cast_unchecked();
            coordinates
                .get(&CFNumber::new_i32(i32::from_be_bytes(*b"wght")))
                .and_then(|n| n.as_cgfloat())
                // CoreText omits an axis at its default (400 for both
                // the fixture and system UI face).
                .unwrap_or(400.0)
        }
    }

    #[test]
    fn variable_named_and_intermediate_system_weights_keep_their_coordinates() {
        let variable = named_variable_font();
        let ui = system_font();
        for weight in [100, 400, 450, 500, 550, 900] {
            let style = ResolvedTextStyle {
                font_weight: weight,
                ..Default::default()
            };
            let font = styled_face(
                variable.clone(),
                FamilyName::Named("Adwaita Sans"),
                &style,
                false,
            );
            // SAFETY: the variable face remains the named family.
            assert_eq!(unsafe { font.family_name() }.to_string(), "Adwaita Sans");
            assert_eq!(weight_coordinate(&font), CGFloat::from(weight));
            if matches!(weight, 450 | 550) {
                let font = styled_face(ui.clone(), FamilyName::System, &style, false);
                assert_eq!(weight_coordinate(&font), CGFloat::from(weight));
            }
        }
    }

    /// The system font has an optical size of its own for each font size,
    /// which `opsz` replaces; its weight and the CJK it falls back to stay.
    #[test]
    fn the_optical_size_of_a_system_font_can_be_set() {
        let set = |size, font_weight, axes| {
            let style = ResolvedTextStyle {
                font_weight,
                font_variation_settings: nsh_core::FontVariationSettings::parse(axes).unwrap(),
                ..Default::default()
            };
            let font = system_font_size_weight(size, font_weight);
            styled_face(font, FamilyName::System, &style, false)
        };
        let bounds = |text, font: &CTFont| {
            let (attr, _) = set_in(text, font);
            let (mut ascent, mut descent, mut leading) = (0.0, 0.0, 0.0);
            // SAFETY: a valid line and out-pointers.
            let width = unsafe {
                CTLine::with_attributed_string(&attr).typographic_bounds(
                    &mut ascent,
                    &mut descent,
                    &mut leading,
                )
            };
            (width, ascent, descent)
        };
        for weight in [400, 500, 550, 900] {
            let normal = set(16.0, weight, "normal");
            let display = set(16.0, weight, "'opsz' 28");
            // Larger optical sizes are set tighter.
            let (wide, tight) = (bounds("Optical", &normal).0, bounds("Optical", &display).0);
            assert!(tight < wide - 1.0, "weight {weight}: {tight} {wide}");
            assert_eq!(weight_coordinate(&display), weight_coordinate(&normal));
            assert_eq!(bounds("中文", &display), bounds("中文", &normal));
        }
        // A smaller one than the font size's, and beside a weight.
        let (normal, text) = (set(40.0, 400, "normal"), set(40.0, 400, "'opsz' 17"));
        assert!(bounds("Optical", &text).0 > bounds("Optical", &normal).0 + 1.0);
        let both = set(16.0, 400, "'opsz' 28, 'wght' 900");
        assert_eq!(weight_coordinate(&both), 900.0);
        let heavy = set(16.0, 400, "'wght' 900");
        assert!(bounds("Optical", &both).0 < bounds("Optical", &heavy).0 - 1.0);
    }

    /// Only a conservative no-growth result is allowed on the fast path:
    /// compare it with the actual token for fonts that have the ellipsis,
    /// fonts that need to fall back, and language / italic attributes.
    #[test]
    fn ellipsis_precheck_never_skips_a_taller_token() {
        let ui = system_font();
        let variable = named_variable_font();
        // SAFETY: valid font and one-unit input/output buffers.
        unsafe {
            let mut ellipsis = 0x2026_u16;
            let mut glyph = 0_u16;
            assert!(!variable.glyphs_for_characters(
                NonNull::from(&mut ellipsis),
                NonNull::from(&mut glyph),
                1,
            ));
        }
        let ping = ping_fang();
        let style = ResolvedTextStyle {
            font_weight: 450,
            ..Default::default()
        };
        let intermediate = styled_face(ui.clone(), FamilyName::System, &style, false);
        let mut skipped = 0;
        let mut grew = 0;
        for font in [
            ui,
            intermediate,
            italic(&system_font()),
            oblique(&ping),
            ping,
            variable,
        ] {
            for language in [None, Some("zh-CN"), Some("ja-JP")] {
                let (source, range) = set_in("H中文", &font);
                // SAFETY: valid attributed string, range and immutable keys.
                unsafe {
                    if let Some(language) = language {
                        CFMutableAttributedString::set_attribute(
                            Some(&source),
                            range,
                            Some(objc2_core_text::kCTLanguageAttributeName),
                            Some(CFString::from_str(language).as_ref()),
                        );
                    }
                    let line = CTLine::with_attributed_string(&source);
                    let token = ellipsis_token(&source, range.length - 1);
                    for than in [&*line, &*make_line("H"), &*token] {
                        let check = ellipsis_reaching_past(&source, range.length - 1, false, than);
                        if check.is_none() {
                            skipped += 1;
                            assert!(
                                !reaches_past(&token, than),
                                "font {:?}, language {language:?}",
                                font.family_name()
                            );
                        }
                        if reaches_past(&token, than) {
                            grew += 1;
                            assert!(check.is_some());
                        }
                    }
                }
            }
        }
        assert!(skipped > 0 && grew > 0);

        // Without a font attribute the token's font can only be known
        // by typesetting it.
        // SAFETY: a valid string; no attribute dictionary.
        let source =
            unsafe { CFAttributedString::new(None, Some(&CFString::from_static_str("H")), None) }
                .unwrap();
        let than = make_line("H");
        // SAFETY: valid source and line; index zero lies within the source.
        unsafe {
            let token = ellipsis_token(&source, 0);
            assert_eq!(
                ellipsis_reaching_past(&source, 0, false, &than).is_some(),
                reaches_past(&token, &than)
            );
        }
    }

    /// Naive reference `line_slot` using raw `source` substrings and
    /// `suggest_frame_size_with_constraints` + `frame` (`None` when a fixed
    /// `lineHeight` overflows).
    unsafe fn reference_line_slot(
        source: &CFAttributedString,
        line: &CTLine,
    ) -> Option<(CGFloat, CGFloat)> {
        let string =
            CFMutableAttributedString::new(None, 0).expect("CFAttributedStringCreateMutable");
        let token: *const CFString = ellipsis_key();
        // SAFETY: caller guarantees `source` and `line` are valid.
        unsafe {
            let runs = line.glyph_runs();
            for r in 0..runs.count() {
                let run = &*runs.value_at_index(r).cast::<CTRun>();
                let attributes = run.attributes();
                let piece = if attributes.contains_ptr_key(token.cast()) {
                    CFAttributedString::new(
                        None,
                        Some(&CFString::from_static_str("\u{2026}")),
                        Some(&attributes),
                    )
                } else {
                    CFAttributedString::with_substring(None, Some(source), run.string_range())
                };
                if let Some(piece) = piece {
                    let end = CFAttributedString::length(&string);
                    CFMutableAttributedString::replace_attributed_string(
                        Some(&string),
                        CFRange {
                            location: end,
                            length: 0,
                        },
                        Some(&piece),
                    );
                }
            }
        }
        let length = CFAttributedString::length(&string);
        let units = CFAttributedString::string(&string).map_or_else(Vec::new, |s| {
            // SAFETY: indices below string length.
            (0..length)
                .map(|i| unsafe { s.character_at_index(i) })
                .collect()
        });
        for (i, unit) in units.into_iter().enumerate() {
            if is_hard_break_unit(unit) {
                // SAFETY: one-unit range within `string`.
                unsafe {
                    CFMutableAttributedString::replace_string(
                        Some(&string),
                        CFRange {
                            location: i as CFIndex,
                            length: 1,
                        },
                        Some(&CFString::from_static_str(" ")),
                    );
                }
            }
        }
        let whole = CFRange {
            location: 0,
            length: 0,
        };
        let attributed: &CFAttributedString = &string;
        // SAFETY: valid attributed string and whole-string range.
        unsafe {
            let framesetter = CTFramesetter::with_attributed_string(attributed);
            let size = framesetter.suggest_frame_size_with_constraints(
                whole,
                None,
                CGSize::new(CGFloat::MAX, CGFloat::MAX),
                std::ptr::null_mut(),
            );
            let rect = CGRect::new(
                CGPoint::new(0.0, 0.0),
                CGSize::new(size.width.ceil() + 1.0, size.height.ceil() + 1.0),
            );
            let path = CGPath::with_rect(rect, std::ptr::null());
            let frame = framesetter.frame(whole, &path, None);
            if frame.lines().count() == 0 {
                return None;
            }
            let mut origin = CGPoint::new(0.0, 0.0);
            frame.line_origins(
                CFRange {
                    location: 0,
                    length: 1,
                },
                NonNull::from(&mut origin),
            );
            let up = rect.size.height - origin.y;
            let down = size.height - up;
            (down >= 0.0).then_some((up, down))
        }
    }

    unsafe fn reference_truncated_line_growth(
        source: &CFAttributedString,
        set: &CTLine,
        shown: &CTLine,
    ) -> (CGFloat, CGFloat) {
        // SAFETY: caller guarantees valid `source`, `set`, and `shown`.
        unsafe {
            if !reaches_past(shown, set) {
                return (0.0, 0.0);
            }
            let (Some((up, down)), Some((shown_up, shown_down))) = (
                reference_line_slot(source, set),
                reference_line_slot(source, shown),
            ) else {
                return (0.0, 0.0);
            };
            ((shown_up - up).max(0.0), (shown_down - down).max(0.0))
        }
    }

    fn system_font_size_weight(size: CGFloat, weight: u16) -> CFRetained<CTFont> {
        #[cfg(target_os = "macos")]
        {
            use objc2_app_kit::{
                NSFont, NSFontWeightBlack, NSFontWeightMedium, NSFontWeightRegular,
            };
            // SAFETY: AppKit font weight constants are immutable statics.
            let ns_weight = unsafe {
                match weight {
                    450..=549 => NSFontWeightMedium,
                    850.. => NSFontWeightBlack,
                    _ => NSFontWeightRegular,
                }
            };
            let font = NSFont::systemFontOfSize_weight(size, ns_weight);
            let ptr = objc2::rc::Retained::into_raw(font).cast::<CTFont>();
            // SAFETY: toll-free bridged `NSFont` -> `CTFont`.
            let ct = unsafe { CFRetained::from_raw(NonNull::new(ptr).expect("non-null font")) };
            styled_face(
                ct,
                FamilyName::System,
                &ResolvedTextStyle {
                    font_size: nsh_core::Points(size as f32),
                    font_weight: weight,
                    ..Default::default()
                },
                false,
            )
        }
        #[cfg(target_os = "ios")]
        {
            use objc2_ui_kit::{
                UIFont, UIFontWeightBlack, UIFontWeightMedium, UIFontWeightRegular,
            };
            // SAFETY: UIKit font weight constants are immutable statics.
            let ui_weight = unsafe {
                match weight {
                    450..=549 => UIFontWeightMedium,
                    850.. => UIFontWeightBlack,
                    _ => UIFontWeightRegular,
                }
            };
            let font = UIFont::systemFontOfSize_weight(size, ui_weight);
            let ptr = objc2::rc::Retained::into_raw(font).cast::<CTFont>();
            // SAFETY: toll-free bridged `UIFont` -> `CTFont`.
            let ct = unsafe { CFRetained::from_raw(NonNull::new(ptr).expect("non-null font")) };
            styled_face(
                ct,
                FamilyName::System,
                &ResolvedTextStyle {
                    font_size: nsh_core::Points(size as f32),
                    font_weight: weight,
                    ..Default::default()
                },
                false,
            )
        }
    }

    fn paragraph_style_with_height(
        min: CGFloat,
        max: CGFloat,
    ) -> CFRetained<objc2_core_text::CTParagraphStyle> {
        use objc2_core_text::{
            CTParagraphStyle, CTParagraphStyleSetting, CTParagraphStyleSpecifier,
        };
        let settings = [
            CTParagraphStyleSetting {
                spec: CTParagraphStyleSpecifier::MinimumLineHeight,
                valueSize: size_of::<CGFloat>(),
                value: NonNull::from(&min).cast(),
            },
            CTParagraphStyleSetting {
                spec: CTParagraphStyleSpecifier::MaximumLineHeight,
                valueSize: size_of::<CGFloat>(),
                value: NonNull::from(&max).cast(),
            },
        ];
        // SAFETY: settings point to live `CGFloat`s of the declared size.
        unsafe { CTParagraphStyle::new(settings.as_ptr(), settings.len()) }
    }

    #[test]
    fn characters_not_asked_about_are_no_marks() {
        for c in ('\0'..=char::MAX).filter(|&c| !may_be_mark(c) && !is_mark(c)) {
            assert!(!mark_set().is_long_character_member(c.into()), "{c:?}");
        }
    }

    #[test]
    fn a_runs_range_stays_inside_the_text() {
        let range = |location, length| CFRange { location, length };
        for (run, shown, len, expected) in [
            // As it is: before an ellipsis, after one, without one.
            ((4, 2), 7, 13, (4, 2)),
            ((9, 4), 3, 13, (9, 4)),
            ((0, 13), 13, 13, (0, 13)),
            // With the characters an ellipsis stands for, and one more.
            ((6, 8), 7, 13, (6, 1)),
            ((6, 5), 7, 13, (6, 1)),
            // Past the end.
            ((9, 8), 3, 13, (9, 4)),
            ((13, 1), 13, 13, (13, 0)),
            ((20, 3), 13, 13, (13, 0)),
            ((4, CFIndex::MAX), 13, 13, (4, 9)),
            // `kCFNotFound`.
            ((-1, 5), 13, 13, (0, 0)),
            ((4, -1), 13, 13, (4, 0)),
        ] {
            assert_eq!(
                text_range(range(run.0, run.1), shown, len),
                range(expected.0, expected.1),
                "{run:?} of a line shown up to {shown} of {len}"
            );
        }
    }

    /// [`can_use_resolved_runs`] finds the ellipsis on every way out, and does
    /// not take the font of the first character hidden for one of the line's.
    #[test]
    fn the_ellipsis_is_found_whatever_the_runs() {
        use objc2_core_text::{CTLineTruncationType, CTTypesetter};

        let font = system_font_size_weight(17.0, 400);
        let hidden = system_font_size_weight(60.0, 400);
        for (name, resolved) in [
            ("two fonts", true),
            ("many runs", false),
            ("no font", false),
        ] {
            let (attr, whole) = set_in("Home Total 1234 and more to hide", &font);
            // SAFETY: ranges within the string and a CTFont for the font key.
            let line = unsafe {
                let set = |start, length, font: Option<&CTFont>| {
                    let range = CFRange {
                        location: start,
                        length,
                    };
                    CFMutableAttributedString::set_attribute(
                        Some(&attr),
                        range,
                        Some(kCTFontAttributeName),
                        font.map(|font| font.as_ref()),
                    );
                };
                match name {
                    // The last character's font is the ellipsis's.
                    "two fonts" => set(4, whole.length - 5, Some(&hidden)),
                    "many runs" => {
                        for at in 0..whole.length / 2 {
                            let font = system_font_size_weight(12.0 + at as CGFloat / 8.0, 400);
                            set(at * 2, 1, Some(&font));
                        }
                    }
                    _ => CFMutableAttributedString::remove_attribute(
                        Some(&attr),
                        whole,
                        Some(kCTFontAttributeName),
                    ),
                }
                CTTypesetter::with_attributed_string(&attr).line(CFRange {
                    location: 0,
                    length: 0,
                })
            };
            // SAFETY: an index within the string.
            let token = unsafe { ellipsis_token(&attr, whole.length - 1) };
            let mut found = 0;
            for width in 20..=400 {
                // SAFETY: valid lines.
                let Some(cut) = (unsafe {
                    line.truncated_line(width.into(), CTLineTruncationType::End, Some(&token))
                }) else {
                    continue;
                };
                // SAFETY: valid lines made of the string's characters.
                let (shown, runs, got) = unsafe {
                    (
                        shown_end(&cut, whole.length),
                        cut.glyph_runs().count(),
                        can_use_resolved_runs(&attr, &cut),
                    )
                };
                // Cut where the hidden font starts, for the two fonts.
                let at = shown == 4 || (name != "two fonts" && shown > 0);
                if shown == whole.length || !at || (name == "many runs" && runs <= 16) {
                    continue;
                }
                found += 1;
                assert_eq!(got, (resolved, shown), "{name}, {width} wide");
            }
            assert!(found > 0, "{name}: no such cut");
        }
    }

    /// A Thai letter whose tone mark starts another span: cut before that
    /// letter, CoreText reports the run before it past the end of the text.
    /// The characters the ellipsis hides are much larger than those around
    /// them, or hold a line break: neither counts for the cut line.
    #[test]
    fn a_cut_lines_runs_stay_inside_the_text() {
        use objc2_core_text::{CTLineTruncationType, CTTypesetter};

        let font = system_font_size_weight(17.0, 400);
        let larger = system_font_size_weight(20.0, 400);
        let hidden = system_font_size_weight(60.0, 400);
        // Without Thai and much taller than the font that has it: a cut line
        // whose first letters are in it is measured in the text's own fonts,
        // not in those of its runs.
        // SAFETY: a font by name; no matrix.
        let tall = unsafe {
            CTFont::with_name(
                &CFString::from_static_str("Zapfino"),
                17.0,
                std::ptr::null(),
            )
        };
        // SAFETY: a valid font.
        assert!(unsafe { tall.ascent() } > 30.0, "Zapfino");
        for (text, first) in [
            ("ญฐ ผู้国家中文", &font),
            ("ญฐ ผู้国家中文", &tall),
            ("ญฐ ผู้한국어", &font),
            ("ญฐ ผู้ Home", &font),
            ("ญฐ ผู้国\n家中文", &font),
            // Tibetan is taller at the same size too.
            ("ญฐ ผู้བསྒྲུབ Home", &font),
        ] {
            let mut past = 0;
            let (attr, whole) = set_in(text, &font);
            let hard_break = text.encode_utf16().position(|unit| unit == 0x0a);
            // SAFETY: a valid attributed string, ranges within it and CTFonts
            // for the font key.
            let line = unsafe {
                // The last character's font is the ellipsis's.
                for (font, start, end) in [
                    (first, 0, 2),
                    (&larger, 5, whole.length),
                    (&hidden, 6, whole.length - 1),
                ] {
                    CFMutableAttributedString::set_attribute(
                        Some(&attr),
                        CFRange {
                            location: start,
                            length: end - start,
                        },
                        Some(kCTFontAttributeName),
                        Some(font.as_ref()),
                    );
                }
                CTTypesetter::with_attributed_string(&attr).line(CFRange {
                    location: 0,
                    length: 0,
                })
            };
            // SAFETY: an index within the string.
            let token = unsafe { ellipsis_token(&attr, whole.length - 1) };
            for width in 30..=120 {
                // SAFETY: valid lines.
                let Some(cut) = (unsafe {
                    line.truncated_line(width.into(), CTLineTruncationType::End, Some(&token))
                }) else {
                    continue;
                };
                if !line_has_ellipsis_token(&cut) {
                    continue;
                }
                let of = format!("{text} {width} wide");
                // SAFETY: valid lines made of the string's characters; the
                // line's own run array (of CTRuns); ranges checked to lie
                // within the string.
                unsafe {
                    let shown = shown_end(&cut, whole.length);
                    let runs = cut.glyph_runs();
                    let mut end = 0;
                    for i in 0..runs.count() {
                        let run = &*runs.value_at_index(i).cast::<CTRun>();
                        let key: *const CFString = ellipsis_key();
                        if run.attributes().contains_ptr_key(key.cast()) {
                            continue;
                        }
                        let range = run.string_range();
                        past += i32::from(range.location + range.length > whole.length);
                        let range = text_range(range, shown, whole.length);
                        assert_eq!(range.location, end, "{of}: the next characters");
                        end += range.length;
                    }
                    assert_eq!(end, shown, "{of}: the characters before the ellipsis");
                    let breaks = hard_break.is_some_and(|at| (at as CFIndex) < shown);
                    assert_eq!(line_has_hard_break(&attr, &cut), breaks, "{of}: a break");
                    if breaks {
                        // A frame would set it on two lines.
                        continue;
                    }
                    // The line's place is that of those characters with one.
                    let string = CFMutableAttributedString::new(None, 0).expect("a string");
                    for piece in [
                        CFAttributedString::with_substring(
                            None,
                            Some(&attr),
                            CFRange {
                                location: 0,
                                length: shown,
                            },
                        ),
                        CFAttributedString::with_substring(
                            None,
                            Some(&attr),
                            CFRange {
                                location: whole.length - 1,
                                length: 1,
                            },
                        ),
                    ] {
                        let at = CFRange {
                            location: CFAttributedString::length(&string),
                            length: 0,
                        };
                        CFMutableAttributedString::replace_attributed_string(
                            Some(&string),
                            at,
                            piece.as_deref(),
                        );
                    }
                    CFMutableAttributedString::replace_string(
                        Some(&string),
                        CFRange {
                            location: shown,
                            length: 1,
                        },
                        Some(&CFString::from_static_str("\u{2026}")),
                    );
                    let expected = frame_slot(&CTFramesetter::with_attributed_string(&string), {
                        CFRange {
                            location: 0,
                            length: 0,
                        }
                    });
                    let (LineSlot::Fit(up, down), LineSlot::Fit(expected_up, expected_down)) =
                        (line_slot(&attr, &cut), expected)
                    else {
                        panic!("{of}: no line height is fixed");
                    };
                    assert_eq!((up, down), (expected_up, expected_down), "{of}");
                }
            }
            assert!(past > 0, "{text}: no run went past the end of the text");
        }
    }

    #[test]
    fn truncated_line_growth_fast_path_matches_reference_slot() {
        use objc2_core_text::{CTLineTruncationType, kCTParagraphStyleAttributeName};

        let font_450 = system_font_size_weight(14.0, 450);
        let font_900 = system_font_size_weight(14.0, 900);
        let font_20 = system_font_size_weight(20.0, 400);
        let font_14 = system_font_size_weight(14.0, 400);
        let font_42 = system_font_size_weight(42.0, 400);
        let font_10 = system_font_size_weight(10.0, 400);
        // SAFETY: valid font name and positive size.
        let tnr_14 = unsafe {
            CTFont::with_name(
                &CFString::from_static_str("TimesNewRomanPSMT"),
                14.0,
                std::ptr::null(),
            )
        };

        let sample = "测试中文截断测量性能测试中文截断测量性能测试中文截断测量性能";

        // 1. Uniform CJK across fonts, line heights, and truncation modes.
        for (name, font) in [
            ("450", &font_450),
            ("900", &font_900),
            ("20pt", &font_20),
            ("14pt", &font_14),
            ("tnr14", &tnr_14),
        ] {
            // CoreText (macOS 27.0) sets the first Chinese text of a process
            // in the 20 point system font 2 points higher than any later
            // one. The reference typesets anew, so the text compared with it
            // must not be the first.
            let (first, whole) = set_in(sample, font);
            // SAFETY: a valid attributed string and its range.
            unsafe { frame_slot(&CTFramesetter::with_attributed_string(&first), whole) };
            for lh in [0.0, 20.0, 24.0] {
                let (attr, range) = set_in(sample, font);
                if lh > 0.0 {
                    let pstyle = paragraph_style_with_height(lh, lh);
                    // SAFETY: valid attributed string, range, and paragraph style.
                    unsafe {
                        CFMutableAttributedString::set_attribute(
                            Some(&attr),
                            range,
                            Some(kCTParagraphStyleAttributeName),
                            Some(pstyle.as_ref()),
                        );
                    }
                }
                let source: &CFAttributedString = &attr;
                // SAFETY: valid attributed string and line ranges.
                unsafe {
                    let framesetter = CTFramesetter::with_attributed_string(source);
                    let typesetter = framesetter.typesetter();
                    let first_len = typesetter.suggest_line_break(0, 140.0);
                    let set = typesetter.line(CFRange {
                        location: 0,
                        length: first_len,
                    });
                    let rest = typesetter.line(CFRange {
                        location: 0,
                        length: range.length,
                    });
                    let token = ellipsis_token(source, range.length - 1);
                    for mode in [
                        CTLineTruncationType::End,
                        CTLineTruncationType::Start,
                        CTLineTruncationType::Middle,
                    ] {
                        let shown = rest.truncated_line(140.0, mode, Some(&token)).unwrap();
                        let expected = reference_truncated_line_growth(source, &set, &shown);
                        let cold_no_cache =
                            truncated_line_growth(&framesetter, source, &set, &shown, None);
                        let mut cache: Option<Box<TruncationGrowthCache>> = None;
                        let cold_cached = truncated_line_growth(
                            &framesetter,
                            source,
                            &set,
                            &shown,
                            Some(&mut cache),
                        );
                        let warm_cached = truncated_line_growth(
                            &framesetter,
                            source,
                            &set,
                            &shown,
                            Some(&mut cache),
                        );
                        assert_eq!(
                            cold_no_cache, expected,
                            "{name} lh={lh} mode={mode:?} cold_no_cache"
                        );
                        assert_eq!(
                            cold_cached, expected,
                            "{name} lh={lh} mode={mode:?} cold_cached"
                        );
                        assert_eq!(
                            warm_cached, expected,
                            "{name} lh={lh} mode={mode:?} warm_cached"
                        );
                    }
                }
            }
        }

        // 2. Mixed sizes: 14pt 450 CJK + 42pt Latin.
        {
            let attr =
                CFMutableAttributedString::new(None, 0).expect("CFMutableAttributedString::new");
            let s = Some(&*attr);
            let head = "测试中文截断测量性能测试中文";
            let tail = " BIG";
            let head_len = head.encode_utf16().count() as CFIndex;
            let tail_len = tail.encode_utf16().count() as CFIndex;
            // SAFETY: valid mutable attributed string and font attributes.
            unsafe {
                CFMutableAttributedString::replace_string(
                    s,
                    CFRange {
                        location: 0,
                        length: 0,
                    },
                    Some(&CFString::from_str(&format!("{head}{tail}"))),
                );
                CFMutableAttributedString::set_attribute(
                    s,
                    CFRange {
                        location: 0,
                        length: head_len,
                    },
                    Some(kCTFontAttributeName),
                    Some(font_450.as_ref()),
                );
                CFMutableAttributedString::set_attribute(
                    s,
                    CFRange {
                        location: head_len,
                        length: tail_len,
                    },
                    Some(kCTFontAttributeName),
                    Some(font_42.as_ref()),
                );
                let source: &CFAttributedString = &attr;
                let framesetter = CTFramesetter::with_attributed_string(source);
                let typesetter = framesetter.typesetter();
                let first_len = typesetter.suggest_line_break(0, 120.0);
                let set = typesetter.line(CFRange {
                    location: 0,
                    length: first_len,
                });
                let rest = typesetter.line(CFRange {
                    location: 0,
                    length: head_len + tail_len,
                });
                let token = ellipsis_token(source, head_len + tail_len - 1);
                for mode in [
                    CTLineTruncationType::End,
                    CTLineTruncationType::Start,
                    CTLineTruncationType::Middle,
                ] {
                    let shown = rest.truncated_line(120.0, mode, Some(&token)).unwrap();
                    let expected = reference_truncated_line_growth(source, &set, &shown);
                    let actual = truncated_line_growth(&framesetter, source, &set, &shown, None);
                    assert_eq!(actual, expected, "mixed 450+42 mode={mode:?}");
                }
            }
        }

        // 3. Subtle counterexample: tall primary font with CJK fallback + 10pt small ellipsis in Start mode.
        // No run resolves to the tall source font (`Zapfino` across macOS versions, and `font_450` on
        // macOS 26/27), so `can_use_resolved_runs` must reject the resolved-run fast path and match
        // the reference elevation.
        // SAFETY: valid font name and positive size.
        let zapfino_14 = unsafe {
            CTFont::with_name(
                &CFString::from_static_str("Zapfino"),
                14.0,
                std::ptr::null(),
            )
        };
        for (name, primary_font, require_rejected) in [
            ("14pt 450 CJK + 10pt ellipsis Start", &font_450, false),
            ("14pt Zapfino CJK + 10pt ellipsis Start", &zapfino_14, true),
        ] {
            let attr =
                CFMutableAttributedString::new(None, 0).expect("CFMutableAttributedString::new");
            let s = Some(&*attr);
            let body = "测试中文截断测量性能测试中文截断测量性能.";
            let body_len = body.encode_utf16().count() as CFIndex;
            // SAFETY: valid mutable attributed string and font attributes.
            unsafe {
                CFMutableAttributedString::replace_string(
                    s,
                    CFRange {
                        location: 0,
                        length: 0,
                    },
                    Some(&CFString::from_str(body)),
                );
                CFMutableAttributedString::set_attribute(
                    s,
                    CFRange {
                        location: 0,
                        length: body_len - 1,
                    },
                    Some(kCTFontAttributeName),
                    Some(primary_font.as_ref()),
                );
                CFMutableAttributedString::set_attribute(
                    s,
                    CFRange {
                        location: body_len - 1,
                        length: 1,
                    },
                    Some(kCTFontAttributeName),
                    Some(font_10.as_ref()),
                );
                let source: &CFAttributedString = &attr;
                let framesetter = CTFramesetter::with_attributed_string(source);
                let typesetter = framesetter.typesetter();
                let first_len = typesetter.suggest_line_break(0, 120.0);
                let set = typesetter.line(CFRange {
                    location: 0,
                    length: first_len,
                });
                let rest = typesetter.line(CFRange {
                    location: 0,
                    length: body_len,
                });
                let token = ellipsis_token(source, body_len - 1);
                let shown = rest
                    .truncated_line(120.0, CTLineTruncationType::Start, Some(&token))
                    .unwrap();
                if require_rejected {
                    assert!(!can_use_resolved_runs(source, &shown).0, "{name}");
                }
                let expected = reference_truncated_line_growth(source, &set, &shown);
                let actual = truncated_line_growth(&framesetter, source, &set, &shown, None);
                assert_eq!(actual, expected, "{name}");
            }
        }

        // 4. Hard break `\n` inside `set` and `shown`.
        {
            let (attr, range) = set_in("测试中文\n测试中文截断测量性能测试中文", &font_450);
            let source: &CFAttributedString = &attr;
            // SAFETY: valid attributed string and ranges.
            unsafe {
                let framesetter = CTFramesetter::with_attributed_string(source);
                let typesetter = framesetter.typesetter();
                let first_len = typesetter.suggest_line_break(0, 140.0);
                let set = typesetter.line(CFRange {
                    location: 0,
                    length: first_len,
                });
                let rest = typesetter.line(CFRange {
                    location: 0,
                    length: range.length,
                });
                let token = ellipsis_token(source, range.length - 1);
                let shown = rest
                    .truncated_line(140.0, CTLineTruncationType::Middle, Some(&token))
                    .unwrap();
                let expected = reference_truncated_line_growth(source, &set, &shown);
                let mut cache = None;
                let actual =
                    truncated_line_growth(&framesetter, source, &set, &shown, Some(&mut cache));
                assert_eq!(actual, expected, "hard break in set/shown");
                assert!(cache.is_none());
            }
        }

        // 5. Inline attachment (40pt tall) with `lineHeight = 0.0` and `lineHeight = 20.0` (`max = 40.0`).
        {
            unsafe extern "C-unwind" fn get_ascent(_: NonNull<c_void>) -> CGFloat {
                30.0
            }
            unsafe extern "C-unwind" fn get_descent(_: NonNull<c_void>) -> CGFloat {
                10.0
            }
            unsafe extern "C-unwind" fn get_width(_: NonNull<c_void>) -> CGFloat {
                20.0
            }
            static CALLBACKS: CTRunDelegateCallbacks = CTRunDelegateCallbacks {
                version: kCTRunDelegateCurrentVersion as CFIndex,
                dealloc: None,
                getAscent: Some(get_ascent),
                getDescent: Some(get_descent),
                getWidth: Some(get_width),
            };
            // SAFETY: static callbacks, sentinel pointer never dereferenced.
            let delegate =
                unsafe { CTRunDelegate::new(NonNull::from(&CALLBACKS), std::ptr::dangling_mut()) }
                    .expect("CTRunDelegate");

            for (lh, max_lh) in [(0.0, 0.0), (20.0, 40.0)] {
                let attr = CFMutableAttributedString::new(None, 0)
                    .expect("CFMutableAttributedString::new");
                let s = Some(&*attr);
                let text = "测试中文截断测量性能测试中文\u{fffc}";
                let len = text.encode_utf16().count() as CFIndex;
                // SAFETY: valid attributed string and attributes.
                unsafe {
                    CFMutableAttributedString::replace_string(
                        s,
                        CFRange {
                            location: 0,
                            length: 0,
                        },
                        Some(&CFString::from_str(text)),
                    );
                    CFMutableAttributedString::set_attribute(
                        s,
                        CFRange {
                            location: 0,
                            length: len,
                        },
                        Some(kCTFontAttributeName),
                        Some(font_450.as_ref()),
                    );
                    CFMutableAttributedString::set_attribute(
                        s,
                        CFRange {
                            location: len - 1,
                            length: 1,
                        },
                        Some(kCTRunDelegateAttributeName),
                        Some(delegate.as_ref()),
                    );
                    if lh > 0.0 {
                        let pstyle = paragraph_style_with_height(lh, max_lh);
                        CFMutableAttributedString::set_attribute(
                            s,
                            CFRange {
                                location: 0,
                                length: len,
                            },
                            Some(kCTParagraphStyleAttributeName),
                            Some(pstyle.as_ref()),
                        );
                    }
                    let source: &CFAttributedString = &attr;
                    let framesetter = CTFramesetter::with_attributed_string(source);
                    let typesetter = framesetter.typesetter();
                    let first_len = typesetter.suggest_line_break(0, 120.0);
                    let set = typesetter.line(CFRange {
                        location: 0,
                        length: first_len,
                    });
                    let rest = typesetter.line(CFRange {
                        location: 0,
                        length: len,
                    });
                    let token = ellipsis_token(source, len - 2);
                    let shown = rest
                        .truncated_line(120.0, CTLineTruncationType::Start, Some(&token))
                        .unwrap();
                    let expected = reference_truncated_line_growth(source, &set, &shown);
                    let actual = truncated_line_growth(&framesetter, source, &set, &shown, None);
                    assert_eq!(actual, expected, "attachment lh={lh}/{max_lh}");
                }
            }
        }
    }

    #[test]
    fn run_fonts_match_only_the_active_pointers_in_order() {
        let small = system_font_size_weight(14.0, 400);
        let large = system_font_size_weight(28.0, 400);
        let mut ptrs = [std::ptr::null(); MAX_CACHED_RUN_FONTS];
        ptrs[0] = &*small as *const CTFont;
        ptrs[1] = &*large as *const CTFont;

        let mut cached = RunFonts::default();
        cached.fonts[0] = Some(small);
        cached.len = 1;
        assert!(cached.matches(&ptrs, 1));
        assert!(!cached.matches(&ptrs, 2));

        cached.fonts[1] = Some(large);
        cached.len = 2;
        assert!(cached.matches(&ptrs, 2));
        ptrs.swap(0, 1);
        assert!(!cached.matches(&ptrs, 2));
    }

    #[test]
    fn truncation_growth_cache_hits_across_widths_with_matching_result() {
        use objc2_core_text::CTLineTruncationType;

        let font_14 = system_font_size_weight(14.0, 400);
        let font_28 = system_font_size_weight(28.0, 400);
        let body = "alpha beta gamma delta epsilon zeta eta theta iota kappa ";
        let suffix = ".";
        let body_len = body.encode_utf16().count() as CFIndex;
        let suffix_len = suffix.encode_utf16().count() as CFIndex;
        let total_len = body_len + suffix_len;
        let attr = CFMutableAttributedString::new(None, 0).expect("CFMutableAttributedString::new");
        let s = Some(&*attr);
        // SAFETY: valid mutable attributed string, font attributes, and line ranges.
        unsafe {
            CFMutableAttributedString::replace_string(
                s,
                CFRange {
                    location: 0,
                    length: 0,
                },
                Some(&CFString::from_str(&format!("{body}{suffix}"))),
            );
            CFMutableAttributedString::set_attribute(
                s,
                CFRange {
                    location: 0,
                    length: body_len,
                },
                Some(kCTFontAttributeName),
                Some(font_14.as_ref()),
            );
            CFMutableAttributedString::set_attribute(
                s,
                CFRange {
                    location: body_len,
                    length: suffix_len,
                },
                Some(kCTFontAttributeName),
                Some(font_28.as_ref()),
            );
            let source: &CFAttributedString = &attr;
            let framesetter = CTFramesetter::with_attributed_string(source);
            let typesetter = framesetter.typesetter();
            let token = ellipsis_token(source, total_len - 1);

            let len_110 = typesetter.suggest_line_break(0, 110.0);
            assert!(len_110 < body_len);
            let set_110 = typesetter.line(CFRange {
                location: 0,
                length: len_110,
            });
            let rest = typesetter.line(CFRange {
                location: 0,
                length: total_len,
            });
            let shown_110 = rest
                .truncated_line(110.0, CTLineTruncationType::End, Some(&token))
                .unwrap();

            let len_160 = typesetter.suggest_line_break(0, 160.0);
            assert!(len_160 < body_len);
            assert_ne!(len_110, len_160);
            let set_160 = typesetter.line(CFRange {
                location: 0,
                length: len_160,
            });
            let shown_160 = rest
                .truncated_line(160.0, CTLineTruncationType::End, Some(&token))
                .unwrap();

            let mut cache: Option<Box<TruncationGrowthCache>> = None;
            let first =
                truncated_line_growth(&framesetter, source, &set_110, &shown_110, Some(&mut cache));
            assert_eq!(
                std::mem::size_of::<Option<Box<TruncationGrowthCache>>>(),
                std::mem::size_of::<usize>()
            );
            assert_ne!(first, (0.0, 0.0));
            let entry = cache.as_ref().expect("cache populated");
            let (sp, sl) = collect_run_font_ptrs(&set_160).expect("set_160 fonts");
            let (shp, shl) = collect_run_font_ptrs(&shown_160).expect("shown_160 fonts");
            assert!(entry.set.matches(&sp, sl));
            assert!(entry.shown.matches(&shp, shl));

            let second =
                truncated_line_growth(&framesetter, source, &set_160, &shown_160, Some(&mut cache));
            let cold = truncated_line_growth(&framesetter, source, &set_160, &shown_160, None);
            assert_eq!(second, cold);
            assert_eq!(second, first);
        }
    }

    #[test]
    fn fixed_line_height_overflow_does_not_grow_at_one_point_boundary() {
        use objc2_core_text::{CTLineTruncationType, kCTParagraphStyleAttributeName};

        let font_14 = system_font_size_weight(14.0, 400);
        let pstyle = paragraph_style_with_height(20.0, 20.0);

        // 30 pt under `lineHeight: 20` yields `up = 21.0`, `total = 20.0`,
        // `down = -1.0` in CoreText; 42 pt yields `up = 26.0`, `down = -6.0`.
        // Neither may grow the fixed `lineHeight`.
        for end_size in [30.0, 42.0] {
            let font_big = system_font_size_weight(end_size, 400);
            let attr =
                CFMutableAttributedString::new(None, 0).expect("CFMutableAttributedString::new");
            let s = Some(&*attr);
            let head = "alpha beta gamma delta epsilon ";
            let tail = "OMEGA";
            let head_len = head.encode_utf16().count() as CFIndex;
            let tail_len = tail.encode_utf16().count() as CFIndex;
            let total_len = head_len + tail_len;
            // SAFETY: valid mutable attributed string and attributes.
            unsafe {
                CFMutableAttributedString::replace_string(
                    s,
                    CFRange {
                        location: 0,
                        length: 0,
                    },
                    Some(&CFString::from_str(&format!("{head}{tail}"))),
                );
                CFMutableAttributedString::set_attribute(
                    s,
                    CFRange {
                        location: 0,
                        length: head_len,
                    },
                    Some(kCTFontAttributeName),
                    Some(font_14.as_ref()),
                );
                CFMutableAttributedString::set_attribute(
                    s,
                    CFRange {
                        location: head_len,
                        length: tail_len,
                    },
                    Some(kCTFontAttributeName),
                    Some(font_big.as_ref()),
                );
                CFMutableAttributedString::set_attribute(
                    s,
                    CFRange {
                        location: 0,
                        length: total_len,
                    },
                    Some(kCTParagraphStyleAttributeName),
                    Some(pstyle.as_ref()),
                );
                let source: &CFAttributedString = &attr;
                let framesetter = CTFramesetter::with_attributed_string(source);
                let typesetter = framesetter.typesetter();
                let first_len = typesetter.suggest_line_break(0, 140.0);
                let set = typesetter.line(CFRange {
                    location: 0,
                    length: first_len,
                });
                let rest = typesetter.line(CFRange {
                    location: 0,
                    length: total_len,
                });
                let token = ellipsis_token(source, total_len - 1);
                for mode in [
                    CTLineTruncationType::End,
                    CTLineTruncationType::Start,
                    CTLineTruncationType::Middle,
                ] {
                    let shown = rest.truncated_line(140.0, mode, Some(&token)).unwrap();
                    let growth = truncated_line_growth(&framesetter, source, &set, &shown, None);
                    assert_eq!(growth, (0.0, 0.0), "end_size={end_size} mode={mode:?}");
                }
            }
        }
    }

    /// A raised word reaches less far below the baseline than its font, a
    /// lowered one less far above: the end that a head ellipsis keeps can reach
    /// further than the line it replaces.
    #[test]
    fn a_kept_end_reaches_past_a_shifted_start() {
        use objc2_core_foundation::CFNumber;
        use objc2_core_text::{CTLineTruncationType, kCTBaselineOffsetAttributeName};

        let big = system_font_size_weight(40.0, 400);
        let small = system_font_size_weight(17.0, 400);
        for shift in [20.0, -30.0] {
            let (attr, whole) = set_in("Shifted start, then a plain end", &small);
            let start = CFRange {
                location: 0,
                length: 7,
            };
            let offset = CFNumber::new_cgfloat(shift);
            // SAFETY: a valid attributed string, ranges and attributes.
            unsafe {
                let attributes: [(_, &CFType); 2] = [
                    (kCTFontAttributeName, &big),
                    (kCTBaselineOffsetAttributeName, &offset),
                ];
                for (key, value) in attributes {
                    CFMutableAttributedString::set_attribute(
                        Some(&attr),
                        start,
                        Some(key),
                        Some(value),
                    );
                }
                let source: &CFAttributedString = &attr;
                let framesetter = CTFramesetter::with_attributed_string(source);
                let typesetter = framesetter.typesetter();
                let set = typesetter.line(start);
                let token = ellipsis_token(source, whole.length - 1);
                let shown = typesetter
                    .line(whole)
                    .truncated_line(100.0, CTLineTruncationType::Start, Some(&token))
                    .expect("a truncated line");
                let growth = truncated_line_growth(&framesetter, source, &set, &shown, None);
                assert_eq!(
                    growth,
                    reference_truncated_line_growth(source, &set, &shown),
                    "raised by {shift}"
                );
                assert!(
                    growth.0.max(growth.1) > 3.0,
                    "raised by {shift}: {growth:?}"
                );
            }
        }
    }

    #[test]
    fn fixed_line_height_head_truncation_with_overflowing_start_does_not_grow() {
        use std::ffi::c_void;

        use objc2_core_text::{
            CTLineTruncationType, CTRunDelegate, CTRunDelegateCallbacks,
            kCTParagraphStyleAttributeName, kCTRunDelegateAttributeName,
            kCTRunDelegateCurrentVersion,
        };

        unsafe extern "C-unwind" fn get_ascent(_: NonNull<c_void>) -> CGFloat {
            8.0
        }
        unsafe extern "C-unwind" fn get_descent(_: NonNull<c_void>) -> CGFloat {
            11.0
        }
        unsafe extern "C-unwind" fn get_width(_: NonNull<c_void>) -> CGFloat {
            10.0
        }
        static CALLBACKS: CTRunDelegateCallbacks = CTRunDelegateCallbacks {
            version: kCTRunDelegateCurrentVersion as CFIndex,
            dealloc: None,
            getAscent: Some(get_ascent),
            getDescent: Some(get_descent),
            getWidth: Some(get_width),
        };

        // SAFETY: static callbacks, sentinel pointer never dereferenced.
        let delegate =
            unsafe { CTRunDelegate::new(NonNull::from(&CALLBACKS), std::ptr::dangling_mut()) }
                .expect("CTRunDelegate");
        let font_14 = system_font_size_weight(14.0, 400);
        let pstyle = paragraph_style_with_height(20.0, 20.0);

        for start_size in [30.0, 42.0] {
            let font_big = system_font_size_weight(start_size, 400);
            let attr =
                CFMutableAttributedString::new(None, 0).expect("CFMutableAttributedString::new");
            let s = Some(&*attr);
            let big = "BIG ";
            let mid = "alpha beta gamma delta epsilon zeta eta ";
            let attach = "\u{fffc}";
            let tail = " end";
            let big_len = big.encode_utf16().count() as CFIndex;
            let mid_len = mid.encode_utf16().count() as CFIndex;
            let attach_loc = big_len + mid_len;
            let attach_len = attach.encode_utf16().count() as CFIndex;
            let total_len = attach_loc + attach_len + tail.encode_utf16().count() as CFIndex;

            // SAFETY: valid mutable attributed string and CoreText attributes.
            unsafe {
                CFMutableAttributedString::replace_string(
                    s,
                    CFRange {
                        location: 0,
                        length: 0,
                    },
                    Some(&CFString::from_str(&format!("{big}{mid}{attach}{tail}"))),
                );
                CFMutableAttributedString::set_attribute(
                    s,
                    CFRange {
                        location: 0,
                        length: big_len,
                    },
                    Some(kCTFontAttributeName),
                    Some(font_big.as_ref()),
                );
                CFMutableAttributedString::set_attribute(
                    s,
                    CFRange {
                        location: big_len,
                        length: total_len - big_len,
                    },
                    Some(kCTFontAttributeName),
                    Some(font_14.as_ref()),
                );
                CFMutableAttributedString::set_attribute(
                    s,
                    CFRange {
                        location: attach_loc,
                        length: attach_len,
                    },
                    Some(kCTRunDelegateAttributeName),
                    Some(delegate.as_ref()),
                );
                CFMutableAttributedString::set_attribute(
                    s,
                    CFRange {
                        location: 0,
                        length: total_len,
                    },
                    Some(kCTParagraphStyleAttributeName),
                    Some(pstyle.as_ref()),
                );

                let source: &CFAttributedString = &attr;
                let framesetter = CTFramesetter::with_attributed_string(source);
                let typesetter = framesetter.typesetter();
                let first_len = typesetter.suggest_line_break(0, 140.0);
                let set = typesetter.line(CFRange {
                    location: 0,
                    length: first_len,
                });
                let rest = typesetter.line(CFRange {
                    location: 0,
                    length: total_len,
                });
                let token = ellipsis_token(source, total_len - 1);
                for mode in [CTLineTruncationType::Start, CTLineTruncationType::Middle] {
                    let shown = rest.truncated_line(140.0, mode, Some(&token)).unwrap();
                    if mode == CTLineTruncationType::Start {
                        assert!(reaches_past(&shown, &set), "start_size={start_size}");
                    }
                    let growth = truncated_line_growth(&framesetter, source, &set, &shown, None);
                    assert_eq!(growth, (0.0, 0.0), "start_size={start_size} mode={mode:?}");
                    assert_eq!(
                        growth,
                        reference_truncated_line_growth(source, &set, &shown),
                        "start_size={start_size} mode={mode:?}"
                    );
                    let mut cache = None;
                    assert_eq!(
                        truncated_line_growth(&framesetter, source, &set, &shown, Some(&mut cache)),
                        (0.0, 0.0),
                        "start_size={start_size} mode={mode:?} cached"
                    );
                }
            }
        }
    }

    /// The typeset runs of `string`: each one's text, its font's shear and
    /// whether that font is an italic face.
    fn typeset(string: &CFMutableAttributedString) -> Vec<(String, CGFloat, bool)> {
        let attributed: &CFAttributedString = string;
        let text = attributed.string().expect("a string").to_string();
        let utf16: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: a valid attributed string; the line's own run array (of
        // CTRuns) and attribute dictionaries, whose font values are CTFonts.
        unsafe {
            let line = CTLine::with_attributed_string(attributed);
            let runs = line.glyph_runs();
            (0..runs.count())
                .map(|i| {
                    let run = &*runs.value_at_index(i).cast::<CTRun>();
                    let attributes = run.attributes();
                    let attributes: &CFDictionary<CFString, CFType> = attributes.cast_unchecked();
                    let font = attributes
                        .get(kCTFontAttributeName)
                        .and_then(|f| f.downcast::<CTFont>().ok())
                        .expect("a font");
                    let at = run.string_range();
                    let (start, end) = (at.location as usize, (at.location + at.length) as usize);
                    (
                        String::from_utf16_lossy(&utf16[start..end]),
                        font.matrix().c,
                        font.symbolic_traits()
                            .contains(CTFontSymbolicTraits::TraitItalic),
                    )
                })
                .collect()
        }
    }

    #[test]
    fn italic_is_the_italic_face_or_the_font_leaning() {
        let face = italic(&system_font());
        let leaning = italic(&ping_fang());
        // SAFETY: valid fonts.
        unsafe {
            assert!(
                face.symbolic_traits()
                    .contains(CTFontSymbolicTraits::TraitItalic)
            );
            assert_eq!(face.matrix().c, 0.0);
            assert!(italic_face(&ping_fang()).is_none());
            assert!((leaning.matrix().c - lean()).abs() < 1e-9);
            assert_eq!(leaning.size(), 16.0);
            assert_eq!(
                leaning.family_name().to_string(),
                ping_fang().family_name().to_string()
            );
        }
    }

    /// The system font's italic face falls back to upright fonts for CJK:
    /// those runs lean, the face's own runs keep their shapes. Which fonts
    /// follows the user's languages: with Korean before Chinese, `体` is in
    /// another font than the characters around it, a run of its own.
    #[test]
    fn cjk_in_the_system_italic_leans() {
        let font = italic(&system_font());
        let (string, range) = set_in("Italic 斜体中文 ABC", &font);
        // The text of the runs that are not in an italic face, each of which
        // has the shear `c`.
        let fallbacks = |c: CGFloat| {
            let runs = typeset(&string);
            for (_, shear, face) in &runs {
                let expected = if *face { 0.0 } else { c };
                assert!((shear - expected).abs() < 1e-9, "{runs:?}, not {c}");
            }
            let fallbacks = runs.into_iter().filter(|(_, _, face)| !face);
            fallbacks.map(|(text, ..)| text).collect::<String>()
        };
        assert_eq!(fallbacks(0.0), "斜体中文", "upright before");
        slant_fallbacks(&string, range, &font);
        assert_eq!(fallbacks(lean()), "斜体中文");
    }

    /// The fonts CoreText falls back to from a leaning font lean with it
    /// (Hangul from PingFang's lean): their runs are left as set.
    #[test]
    fn fallbacks_of_a_leaning_font_lean_with_it() {
        let font = italic(&ping_fang());
        let (string, range) = set_in("苹方 한글", &font);
        let runs = typeset(&string);
        assert!(
            runs.iter()
                .any(|(text, c, _)| text == "한글" && (c - lean()).abs() < 1e-9),
            "{runs:?}"
        );
        slant_fallbacks(&string, range, &font);
        let mut effective = CFRange {
            location: 0,
            length: 0,
        };
        // SAFETY: a valid string, a location within it, a live out range.
        unsafe { string.attribute(0, Some(kCTFontAttributeName), &mut effective) };
        assert_eq!((effective.location, effective.length), (0, range.length));
    }

    /// Text the font has every character of, line breaks included, is
    /// left as it was set: one font throughout.
    #[test]
    fn text_the_italic_face_has_is_left_as_set() {
        let font = italic(&system_font());
        let whole = |s: &str| CFRange {
            location: 0,
            length: s.encode_utf16().count() as CFIndex,
        };
        let latin = "Italic text,\nits second line\r\nand a third";
        assert!(covers(&font, &CFString::from_str(latin), whole(latin)));
        assert!(!covers(
            &font,
            &CFString::from_static_str("Italic 斜体"),
            whole("Italic 斜体")
        ));
        let (string, range) = set_in(latin, &font);
        slant_fallbacks(&string, range, &font);
        let mut effective = CFRange {
            location: 0,
            length: 0,
        };
        // SAFETY: a valid string, a location within it, a live out range.
        let set = unsafe { string.attribute(0, Some(kCTFontAttributeName), &mut effective) };
        assert!(set.is_some_and(|f| std::ptr::eq((&*f as *const CFType).cast::<CTFont>(), &*font)));
        assert_eq!((effective.location, effective.length), (0, range.length));
    }

    /// The system font's baselines at 1x, 2x and 3x, as Chromium 159 places
    /// them on macOS, and Arial's, whose line gap a browser leaves out.
    #[test]
    fn a_strut_stands_on_the_browsers_device_pixel() {
        // Ascent and descent per em, then size, line height and the
        // baseline at each scale.
        let system = (0.966_796_875, 0.210_937_5);
        let arial = (0.905_273_437_5, 0.211_914_062_5);
        for ((ascent, descent), size, line_height, browser) in [
            (system, 11.0, 15.0, [12.0, 11.5, 11.0 + 2.0 / 3.0]),
            (system, 12.0, 16.0, [12.0, 12.5, 12.0 + 1.0 / 3.0]),
            (system, 12.0, 17.0, [13.0, 13.0, 13.0]),
            (system, 12.0, 18.0, [13.0, 13.5, 13.0 + 1.0 / 3.0]),
            (system, 13.0, 20.0, [15.0, 15.0, 15.0]),
            (system, 13.0, 21.0, [15.0, 15.5, 15.0 + 1.0 / 3.0]),
            (system, 14.0, 20.0, [15.0, 15.0, 15.0 + 1.0 / 3.0]),
            (system, 16.0, 24.0, [18.0, 18.0, 18.0]),
            (system, 20.0, 28.0, [21.0, 21.5, 21.0 + 1.0 / 3.0]),
            // A line height below the font's own.
            (system, 12.0, 12.0, [10.0, 10.5, 10.0 + 1.0 / 3.0]),
            (arial, 14.0, 20.0, [15.0, 14.5, 14.0 + 2.0 / 3.0]),
        ] {
            for (scale, browser) in [1.0, 2.0, 3.0].into_iter().zip(browser) {
                let placed = strut_baseline(ascent * size, descent * size, line_height, scale);
                assert!(
                    (placed - browser).abs() < 1e-9,
                    "{size}/{line_height} at {scale}x: {placed}, not {browser}"
                );
            }
        }
    }

    #[test]
    fn a_device_scale_is_shared_and_never_nothing() {
        let scale = DeviceScale::default();
        let engine = scale.clone();
        assert_eq!(engine.get(), 1.0);
        scale.set(2.0);
        assert_eq!(engine.get(), 2.0);
        for bad in [0.0, -1.0, CGFloat::NAN, CGFloat::INFINITY] {
            scale.set(bad);
            assert_eq!(engine.get(), 1.0, "{bad}");
        }
    }

    #[test]
    fn placed_line_ascent_distinguishes_expanded_and_natural_fast_path_lines() {
        // Expanded fixed-height line (small 12.6pt span inside 22.75pt line
        // height): CoreText reports quantized ascent 16.0, total 22.75.
        assert_eq!(placed_line_ascent(16.0, 6.75, 23.0, 7.0, 22.75), 16.0);
        // Natural-height fast path (pure CJK 13pt / 16pt): CoreText leaves
        // typographic bounds at PingFang's raw 11.18 + 1.82 = 13.0 while
        // placing the baseline 13.0pt below the line top (line_top 15 - oy 2).
        assert_eq!(placed_line_ascent(11.18, 1.82, 15.0, 2.0, 16.0), 13.0);
        // Natural-height fast path (22pt / 26pt ASCII: raw 21.27 + 4.64 = 25.91):
        // quantized ascent uses round(21.27) = 21.0, matching line_top - oy.
        assert_eq!(placed_line_ascent(21.27, 4.64, 26.0, 5.0, 26.0), 21.0);
        // Unexpanded taller font (e.g. PingFang 13.78 + 4.42 = 18.20 in 18pt,
        // or 30pt span 29.004 + 6.328 in 26pt): CoreText places the baseline
        // round(ascent) below the line top.
        assert_eq!(placed_line_ascent(13.78, 4.42, 19.0, 5.0, 18.0), 14.0);
        assert_eq!(placed_line_ascent(29.004, 6.328, 61.0, 32.0, 26.0), 29.0);
    }

    #[test]
    fn fixed_line_tops_tracks_quantized_steps_without_drift() {
        // Uniform fixed line height: exact multiples of line_height.
        assert_eq!(
            fixed_line_tops(
                63.0,
                16.0,
                16.0,
                &[50.0, 34.0, 18.0, 2.0],
                &[(12.57, 2.74), (12.57, 2.74), (12.57, 2.74), (11.18, 1.82),],
            ),
            vec![63.0, 47.0, 31.0, 15.0]
        );
        // 13/16 with 20.5pt attachment (16.4, 4.1) on line 0 and ASCII on line 1:
        // CoreText steps line 0 by 20pt (16 + 4), not 20.5pt -> line 1 top is 16.0.
        assert_eq!(
            fixed_line_tops(
                36.0,
                16.0,
                20.5,
                &[20.0, 3.0],
                &[(16.4, 4.1), (12.57, 2.74)],
            ),
            vec![36.0, 16.0]
        );
        // 22/26 with 30pt span (29.004, 6.328) on line 0 and pure CJK on line 1:
        // CoreText steps line 0 by 35pt (29 + 6), not 35.33pt -> line 1 top is 25.0.
        assert_eq!(
            fixed_line_tops(
                60.0,
                26.0,
                36.0,
                &[31.0, 4.0],
                &[(29.004, 6.328), (18.919, 3.081)],
            ),
            vec![60.0, 25.0]
        );
        // Clamped fractional MaximumLineHeight (30.2): line 0's clamped descent 5.2
        // leaves line 1's fast-path ascent an exact integer (21.0).
        let clamped_tops = fixed_line_tops(
            56.0,
            26.0,
            30.2,
            &[31.0, 4.8],
            &[(25.0, 5.2), (21.27, 4.64)],
        );
        assert!((clamped_tops[1] - 25.8).abs() < 1e-6, "{clamped_tops:?}");
    }

    #[test]
    fn near_natural_line_height_and_last_line_deficit_detect_cjk_shortfall() {
        use objc2_core_foundation::{CFArray, CFDictionary, CFType};
        use objc2_core_text::{
            CTFontDescriptor, CTFontUIFontType, CTParagraphStyle, CTParagraphStyleSetting,
            CTParagraphStyleSpecifier, kCTFontCascadeListAttribute, kCTParagraphStyleAttributeName,
        };

        let sys_font = |size: CGFloat| {
            // SAFETY: valid system UI font request.
            unsafe {
                CTFont::new_ui_font_for_language(CTFontUIFontType::System, size, None)
                    .expect("system UI font")
            }
        };
        let sys13 = sys_font(13.0);
        let sys14 = sys_font(14.0);
        let sys16 = sys_font(16.0);
        let sys22 = sys_font(22.0);
        let sys28 = sys_font(28.0);
        let sys30 = sys_font(30.0);

        // Tight matching: only the font's exact natural rounded integer height matches.
        assert!(is_near_natural_line_height(&sys13, 16.0));
        assert!(!is_near_natural_line_height(&sys13, 14.0));
        assert!(!is_near_natural_line_height(&sys13, 15.0));
        assert!(!is_near_natural_line_height(&sys13, 17.0));
        assert!(!is_near_natural_line_height(&sys13, 20.0));
        assert!(!is_near_natural_line_height(&sys13, 16.5));
        assert!(!is_near_natural_line_height(&sys13, 0.0));
        assert!(is_near_natural_line_height(&sys14, 17.0));
        assert!(!is_near_natural_line_height(&sys14, 15.0));
        assert!(!is_near_natural_line_height(&sys14, 16.0));
        assert!(is_near_natural_line_height(&sys16, 18.0));
        assert!(!is_near_natural_line_height(&sys16, 19.0));
        assert!(!is_near_natural_line_height(&sys16, 20.0));
        assert!(is_near_natural_line_height(&sys22, 26.0));
        assert!(!is_near_natural_line_height(&sys22, 25.0));
        assert!(!is_near_natural_line_height(&sys22, 27.0));
        assert!(is_near_natural_line_height(&sys28, 33.0));
        assert!(!is_near_natural_line_height(&sys28, 32.0));
        assert!(!is_near_natural_line_height(&sys28, 34.0));
        // Fonts with leading >= 1pt (e.g. Times New Roman 28pt) still take the
        // fast path at round(ascent) + round(descent), excluding leading.
        let times_name = CFString::from_static_str("Times New Roman");
        // SAFETY: valid font name and positive size.
        let times28 = unsafe { CTFont::with_name(&times_name, 28.0, std::ptr::null()) };
        // SAFETY: valid font reference.
        let (ta, td, tl) = unsafe { (times28.ascent(), times28.descent(), times28.leading()) };
        let times_natural = ta.round() + td.round();
        assert!(is_near_natural_line_height(&times28, times_natural));
        if tl >= 1.0 {
            assert!(!is_near_natural_line_height(
                &times28,
                times_natural + tl.floor(),
            ));
        }

        let make_attr = |content: &str, font: &CTFont, min_lh: CGFloat, max_lh: CGFloat| {
            let attr =
                CFMutableAttributedString::new(None, 0).expect("CFMutableAttributedString::new");
            let whole = CFRange {
                location: 0,
                length: 0,
            };
            let s = Some(&*attr);
            let text = CFString::from_str(content);
            // SAFETY: valid mutable attributed string and whole range.
            unsafe { CFMutableAttributedString::replace_string(s, whole, Some(&text)) };
            let range = CFRange {
                location: 0,
                length: content.encode_utf16().count() as CFIndex,
            };
            let mut min_v = min_lh;
            let mut max_v = max_lh;
            let settings = [
                CTParagraphStyleSetting {
                    spec: CTParagraphStyleSpecifier::MinimumLineHeight,
                    valueSize: std::mem::size_of::<CGFloat>(),
                    value: NonNull::from(&mut min_v).cast(),
                },
                CTParagraphStyleSetting {
                    spec: CTParagraphStyleSpecifier::MaximumLineHeight,
                    valueSize: std::mem::size_of::<CGFloat>(),
                    value: NonNull::from(&mut max_v).cast(),
                },
            ];
            // SAFETY: settings point at live CGFloat values of declared size.
            let ps = unsafe { CTParagraphStyle::new(settings.as_ptr(), settings.len()) };
            // SAFETY: valid range and CoreText attributes.
            unsafe {
                CFMutableAttributedString::set_attribute(
                    s,
                    range,
                    Some(kCTFontAttributeName),
                    Some(font.as_ref()),
                );
                CFMutableAttributedString::set_attribute(
                    s,
                    range,
                    Some(kCTParagraphStyleAttributeName),
                    Some(ps.as_ref()),
                );
            }
            attr
        };

        let whole = CFRange {
            location: 0,
            length: 0,
        };
        let measure_with_deficit = |attr: &CFMutableAttributedString,
                                    lh: CGFloat,
                                    max_lh: CGFloat| {
            // SAFETY: valid attributed string, framesetter, and constraints.
            unsafe {
                let fs = CTFramesetter::with_attributed_string(attr);
                let sug = fs.suggest_frame_size_with_constraints(
                    whole,
                    None,
                    CGSize::new(300.0, CGFloat::MAX),
                    std::ptr::null_mut(),
                );
                let deficit = last_line_height_deficit(&fs, whole, 300.0, sug.height, lh, max_lh);
                (sug.height, deficit)
            }
        };

        // Pin a system-bundled CJK fallback (STHeitiSC-Light) in the cascade
        // list alongside the default system UI fonts so English-locale runners
        // (whose default Han fallback can match SFNS metrics) still exercise
        // the non-zero CoreText last-line shortfall path deterministically.
        let with_cjk_fallback = |font: &CTFont, size: CGFloat| {
            let fb_name = CFString::from_static_str("STHeitiSC-Light");
            // SAFETY: valid system font name and positive size.
            let fb = unsafe { CTFont::with_name(&fb_name, size, std::ptr::null()) };
            // SAFETY: valid font reference.
            let descriptors = [unsafe { fb.font_descriptor() }];
            let list = CFArray::from_retained_objects(&descriptors);
            // SAFETY: immutable CoreText attribute constant.
            let key = unsafe { kCTFontCascadeListAttribute };
            let attributes =
                CFDictionary::<CFString, CFType>::from_slices(&[key], &[list.as_ref()]);
            // SAFETY: cascade-list attribute has documented type; size 0 keeps primary size.
            unsafe {
                let descriptor = CTFontDescriptor::with_attributes(attributes.as_opaque());
                font.copy_with_attributes(0.0, std::ptr::null(), Some(&descriptor))
            }
        };
        let sys13_cjk = with_cjk_fallback(&sys13, 13.0);
        let sys22_cjk = with_cjk_fallback(&sys22, 22.0);
        let sys28_cjk = with_cjk_fallback(&sys28, 28.0);

        let mut observed_shortfall = false;
        for (font, lh) in [
            (&sys13, 16.0),
            (&sys22, 26.0),
            (&sys28, 33.0),
            (&sys13_cjk, 16.0),
            (&sys22_cjk, 26.0),
            (&sys28_cjk, 33.0),
        ] {
            let (sug_cjk, deficit_cjk) =
                measure_with_deficit(&make_attr("用于新对话。", font, lh, lh), lh, lh);
            assert!(
                ((sug_cjk + deficit_cjk) - lh).abs() < 0.01,
                "lh={lh} single CJK: sug {sug_cjk} + deficit {deficit_cjk}"
            );
            if sug_cjk < lh - 0.01 {
                assert!(
                    deficit_cjk > 0.0,
                    "lh={lh} single CJK undermeasured ({sug_cjk}) without positive deficit"
                );
                observed_shortfall = true;
            }

            let (sug_two, deficit_two) = measure_with_deficit(
                &make_attr("2 个模型\n暂时无法读取额度", font, lh, lh),
                lh,
                lh,
            );
            assert!(
                ((sug_two + deficit_two) - 2.0 * lh).abs() < 0.01,
                "lh={lh} two-line CJK: sug {sug_two} + deficit {deficit_two}"
            );
            if sug_two < 2.0 * lh - 0.01 {
                assert!(
                    deficit_two > 0.0,
                    "lh={lh} two-line CJK undermeasured ({sug_two}) without positive deficit"
                );
                observed_shortfall = true;
            }

            let (sug_mix, deficit_mix) =
                measure_with_deficit(&make_attr("2 个模型", font, lh, lh), lh, lh);
            assert!(
                (sug_mix - lh).abs() < 0.01 && deficit_mix.abs() < 0.01,
                "lh={lh} mixed: sug {sug_mix}, deficit {deficit_mix}"
            );
        }
        assert!(
            observed_shortfall,
            "expected at least one of 13/16, 22/26, 28/33 to undermeasure pure CJK"
        );

        // 13/16 with a 20.5pt inline attachment (ascent 16.4, descent 4.1,
        // maxLH = 20.5) on line 0 and plain ASCII on line 1: CoreText suggests
        // exact 36.0pt and deficit must stay 0.0 (not 0.5pt).
        unsafe extern "C-unwind" fn att_ascent(_: NonNull<c_void>) -> CGFloat {
            16.4
        }
        unsafe extern "C-unwind" fn att_descent(_: NonNull<c_void>) -> CGFloat {
            4.1
        }
        unsafe extern "C-unwind" fn att_width(_: NonNull<c_void>) -> CGFloat {
            20.0
        }
        static ATT_CBS: CTRunDelegateCallbacks = CTRunDelegateCallbacks {
            version: kCTRunDelegateCurrentVersion as CFIndex,
            dealloc: None,
            getAscent: Some(att_ascent),
            getDescent: Some(att_descent),
            getWidth: Some(att_width),
        };
        // SAFETY: static callbacks, sentinel pointer never dereferenced.
        let delegate =
            unsafe { CTRunDelegate::new(NonNull::from(&ATT_CBS), std::ptr::dangling_mut()) }
                .expect("CTRunDelegate");
        let att_attr = make_attr("\u{fffc} abc\nHello", &sys13, 16.0, 20.5);
        // SAFETY: valid mutable attributed string and placeholder range.
        unsafe {
            CFMutableAttributedString::set_attribute(
                Some(&*att_attr),
                CFRange {
                    location: 0,
                    length: 1,
                },
                Some(kCTRunDelegateAttributeName),
                Some(delegate.as_ref()),
            );
        }
        let (sug_att, deficit_att) = measure_with_deficit(&att_attr, 16.0, 20.5);
        assert!(
            (sug_att - 36.0).abs() < 0.01 && deficit_att.abs() < 0.01,
            "20.5pt attachment + ASCII: sug={sug_att}, deficit={deficit_att}"
        );

        // 22/26 (maxLH = 36) with a 30pt span on line 0 and pure CJK on line 1:
        // CoreText suggests 60.0pt (35 + 25), lacking exactly 1.0pt -> 61.0pt.
        let mixed_30_cjk = make_attr("Big\n用于新对话。", &sys22, 26.0, 36.0);
        let mixed_30_asc = make_attr("Big\nHello", &sys22, 26.0, 36.0);
        // SAFETY: valid mutable attributed strings and UTF-16 ranges.
        unsafe {
            let big = CFRange {
                location: 0,
                length: 3,
            };
            CFMutableAttributedString::set_attribute(
                Some(&*mixed_30_cjk),
                big,
                Some(kCTFontAttributeName),
                Some(sys30.as_ref()),
            );
            CFMutableAttributedString::set_attribute(
                Some(&*mixed_30_asc),
                big,
                Some(kCTFontAttributeName),
                Some(sys30.as_ref()),
            );
        }
        let (sug_30_cjk, deficit_30_cjk) = measure_with_deficit(&mixed_30_cjk, 26.0, 36.0);
        let (sug_30_asc, deficit_30_asc) = measure_with_deficit(&mixed_30_asc, 26.0, 36.0);
        assert!(
            deficit_30_asc.abs() < 0.01,
            "30pt + ASCII expected 0 deficit, got {deficit_30_asc}"
        );
        assert!(
            ((sug_30_cjk + deficit_30_cjk) - sug_30_asc).abs() < 0.01,
            "30pt + CJK sug({sug_30_cjk}) + deficit({deficit_30_cjk}) should equal ASCII sug({sug_30_asc})"
        );
        if sug_30_cjk < sug_30_asc - 0.01 {
            assert!(
                (deficit_30_cjk - (sug_30_asc - sug_30_cjk)).abs() < 0.01,
                "30pt + CJK deficit should be exact integer shortfall, got {deficit_30_cjk}"
            );
        }
    }
}

#[cfg(test)]
mod language_ranges_tests {
    use super::language_ranges;

    fn tagged(text: &str, language: &str) -> Vec<String> {
        let utf16: Vec<u16> = text.encode_utf16().collect();
        language_ranges(text, language)
            .into_iter()
            .map(|r| String::from_utf16(&utf16[r]).unwrap())
            .collect()
    }

    #[test]
    fn latin_text_gets_no_language_in_english_and_cjk_languages() {
        for language in ["en", "zh", "ja", "ko"] {
            assert!(tagged("Hello, world! 42 café", language).is_empty());
        }
    }

    #[test]
    fn cjk_text_gets_the_language_with_the_punctuation_around_it() {
        assert_eq!(
            tagged("Use “中文，排版” here, and 日本語の「かな」.", "zh"),
            [" “中文，排版” ", " 日本語の「かな」."]
        );
        assert_eq!(tagged("NSH框架v1", "zh"), ["框架"]);
        // Both quotes of a pair, though one only touches Latin.
        assert_eq!(tagged("“NSH” 是框架…", "zh"), ["“", "” 是框架…"]);
        assert_eq!(tagged("第①章 Ⅳ号", "ja"), ["第①章 Ⅳ号"]);
        // Without CJK, the quotes are Latin ones.
        assert!(tagged("“NSH” — ½", "zh").is_empty());
        assert_eq!(tagged("한국어 text", "ko"), ["한국어 "]);
    }

    #[test]
    fn hard_breaks_separate_cjk_language_ranges() {
        for language in ["en", "zh", "ja", "ko"] {
            assert_eq!(tagged("a中\n\n\n\u{200b}", language), ["中"]);
            assert_eq!(tagged("a中\n\n\n文。", language), ["中", "文。"]);
            for separator in [
                "\r", "\r\n", "\u{b}", "\u{c}", "\u{85}", "\u{2028}", "\u{2029}",
            ] {
                let text = format!("a𠀀{separator}中");
                assert_eq!(tagged(&text, language), ["𠀀", "中"]);
            }
        }
    }

    #[test]
    fn variation_selectors_stay_with_their_han_character() {
        // 葛 with an ideographic variation selector (a supplementary-plane
        // character, two UTF-16 units) and a standard variation selector.
        let text = "a 葛\u{E0100}b 神\u{FE00}c";
        assert_eq!(tagged(text, "ja"), [" 葛\u{E0100}", " 神\u{FE00}"]);
    }

    #[test]
    fn marks_stay_with_their_letter() {
        // Thai, Lao, Hindi, Khmer, Burmese and Arabic words ending in a mark
        // that is not a letter, right before Chinese and with a space between.
        for word in ["ผู้", "ที่", "ແລ້", "क्", "ក្", "မြန်", "مرحبًا كتابٌ"]
        {
            assert_eq!(tagged(&format!("{word}中文"), "zh"), ["中文"], "{word}");
            assert_eq!(tagged(&format!("{word} 中文"), "zh"), [" 中文"], "{word}");
            assert_eq!(tagged(&format!("中文{word}"), "zh"), ["中文"], "{word}");
            assert!(tagged(word, "zh").is_empty(), "{word}");
        }
    }

    /// A mark apart from its letter in the language's range is drawn on its
    /// own, beside the letter, which makes the line wider.
    #[test]
    fn marks_are_drawn_on_their_letter() {
        for word in ["ผู้", "ที่", "ใช้"] {
            let text = format!("{word}中文");
            let width = |range: std::ops::Range<usize>| {
                let ranges = std::slice::from_ref(&range);
                // A kern keeps out the space CoreText adds beside CJK
                // where the user's languages have none that is CJK.
                let kern = Some(super::NO_SPACE_KERN);
                let string = super::in_system_font(&text, "zh", ranges, kern);
                // SAFETY: a valid attributed string.
                let line = unsafe { super::CTLine::with_attributed_string(&string) };
                super::line_width(&line)
            };
            let mark = word.encode_utf16().count() - 1;
            let whole = width(0..mark + 3);
            assert!(width(mark..mark + 3) > whole + 1.0, "{word}: apart");
            let [range] = &language_ranges(&text, "zh")[..] else {
                panic!("{word}: one range");
            };
            let got = width(range.clone());
            assert!((got - whole).abs() < 0.01, "{word}: {got}, not {whole}");
        }
    }

    #[test]
    fn other_languages_tag_the_whole_text() {
        assert_eq!(tagged("fi İstanbul", "tr"), ["fi İstanbul"]);
        assert_eq!(tagged("бб", "sr"), ["бб"]);
        assert!(tagged("", "tr").is_empty());
    }
}

#[cfg(test)]
mod cjk_latin_kern_tests {
    use super::*;

    /// Only in English and Korean text with CJK characters, and only against
    /// the user's languages: every other text is typeset as without it.
    #[test]
    fn only_text_with_an_unwanted_space_gets_the_kern() {
        for (language, text, spaced, kern) in [
            ("en", "测120hz", true, true),
            ("ko", "한국 hz", true, true),
            ("en", "测120hz", false, false),
            ("ko", "한국 hz", false, false),
            ("en", "120hz “a”", true, false),
            ("zh", "测120hz", true, false),
            ("zh", "测120hz", false, false),
            ("ja", "測120hz", true, false),
            ("ja", "測120hz", false, false),
            ("tr", "测120hz", true, false),
            // Nothing in it gets the space.
            ("en", "中文，“排版”　中", true, false),
            ("en", "中文😀\n中文\r\n\n中文。", true, false),
            ("ko", "이 문서는, 새로운 방법.\n한국어", true, false),
            // The line break narrows the comma.
            ("en", "，+\n", true, true),
            // Its letters would join differently.
            ("en", "测120hz مرحبا", true, false),
        ] {
            let length = text.encode_utf16().count();
            let ranges = language_ranges(text, language);
            let got = kern_beside(text, language, &ranges, length, || spaced);
            assert_eq!(got.is_some(), kern, "{text:?} in {language}, {spaced}");
            // Zero would turn the font's kerning off.
            assert!(got.is_none_or(|kern| kern > 0.0));
        }
    }

    /// What [`cjk_latin_kern`] relies on, which CoreText does not document:
    /// the kern takes the space even from text whose language has it. In no
    /// need of a user's language, so a system that changes this fails here.
    ///
    /// Against its own pieces, not the same text in a language without the
    /// space: that can take its Han characters from another font, which
    /// follows the user's languages, and they differ in width.
    #[test]
    fn the_kern_takes_the_space_away() {
        for pieces in [
            &["中", "a", "中"][..],
            &["a", "中"],
            &["中文", "120hz", "的"],
        ] {
            let width = |text: &str, kern| {
                let whole = 0..text.encode_utf16().count();
                let string = in_system_font(text, "zh-Hans", std::slice::from_ref(&whole), kern);
                // SAFETY: a valid attributed string.
                let line = unsafe { CTLine::with_attributed_string(&string) };
                line_width(&line)
            };
            let text = pieces.concat();
            let space = |kern| {
                let apart: CGFloat = pieces.iter().map(|piece| width(piece, kern)).sum();
                width(&text, kern) - apart
            };
            assert!(space(None) > 1.0, "{text:?} has a space");
            // A span's own kern replaces it: its letter spacing, or zero
            // for its kerning turned off.
            for kern in [NO_SPACE_KERN, 0.0, 2.0] {
                let space = space(Some(kern));
                assert!(space.abs() < 0.01, "{text:?} with {kern}: {space} left");
            }
        }
    }

    /// The x of a run's first glyph, its width, the space before it and the
    /// UTF-16 offsets it is for.
    type Place = (CGFloat, CGFloat, CGFloat, CFRange);

    /// The runs of `line` and their places.
    fn runs(line: &CTLine) -> (CFRetained<CFArray>, Vec<Place>) {
        // SAFETY: the line's own run array (of CTRuns, none empty).
        unsafe {
            let runs = line.glyph_runs();
            let places = (0..runs.count())
                .map(|i| {
                    let run = &*runs.value_at_index(i).cast::<CTRun>();
                    let (first, width) = run_place(run);
                    let space = space_before_run(&runs, i, first, width);
                    (first, width, space, run.string_range())
                })
                .collect();
            (runs, places)
        }
    }

    const WHOLE: CFRange = CFRange {
        location: 0,
        length: 0,
    };

    /// A run goes from the caret before it to the caret after it, with the
    /// space before its glyphs, if it has one (`spaced`), counted once.
    #[test]
    fn a_runs_edges_are_its_carets() {
        for (text, spaced) in [
            ("中hz", true),
            ("hz中", false),
            ("中hz中", true),
            ("你可以复测120hz的 AVATAR效果", true),
            ("中文，“排版” hz（a）", true),
            // The last glyph of `。，` is as wide as its advance and the
            // space before the run.
            ("中API。，", true),
            ("hz", false),
            ("中文", false),
        ] {
            let whole = 0..text.encode_utf16().count();
            let string = in_system_font(text, "zh-Hans", std::slice::from_ref(&whole), None);
            // SAFETY: a valid attributed string.
            let line = unsafe { CTLine::with_attributed_string(&string) };
            let caret = |i| {
                // SAFETY: a valid line; the secondary offset may be null.
                unsafe { line.offset_for_string_index(i, std::ptr::null_mut()) }
            };
            let mut space = 0.0_f64;
            let (all, places) = runs(&line);
            // SAFETY: the line's runs.
            let mut in_turn = unsafe { RunSpans::new(&all) };
            for (i, (first, width, before, range)) in places.into_iter().enumerate() {
                // SAFETY: a run of the line, alone and after the ones before.
                let (span, next) = unsafe {
                    let alone = RunSpans::new(&all).whole(i as CFIndex);
                    (alone.expect("glyphs"), in_turn.whole(i as CFIndex))
                };
                assert_eq!(next, Some(span), "{text:?} at {}", range.location);
                let (left, right) = (first - before, first - before + width);
                let (start, end) = (caret(range.location), caret(range.location + range.length));
                assert!(
                    (left - start).abs() < 0.001 && (right - end).abs() < 0.001,
                    "{text:?} at {}: {left}..{right}, not {start}..{end}",
                    range.location
                );
                assert!(
                    (span.0 - left).abs() < 0.001 && (span.1 - width).abs() < 0.001,
                    "{text:?} at {}: {span:?}",
                    range.location
                );
                space = space.max(before);
            }
            assert_eq!(space > 1.0, spaced, "{text:?}: {space}");
        }
    }

    /// The first position is that of the first glyph, also where CoreText has
    /// no array of the run's positions to give.
    #[test]
    fn the_first_position_is_that_of_the_first_glyph() {
        let mut arrays = 0;
        for text in [
            "你可以复测120hz的 AVATAR效果",
            "中文，“排版” hz（a）",
            "افتح App وشاهد 设定",
        ] {
            let whole = 0..text.encode_utf16().count();
            let string = in_system_font(text, "zh-Hans", std::slice::from_ref(&whole), None);
            // SAFETY: a valid attributed string.
            let line = unsafe { CTLine::with_attributed_string(&string) };
            let (all, places) = runs(&line);
            assert!(places.len() > 1, "{text:?}");
            for i in 0..places.len() {
                // SAFETY: a run of the line, a buffer of one position per
                // glyph, and null or the run's own array.
                let (positions, copied, own) = unsafe {
                    let run = &*all.value_at_index(i as CFIndex).cast::<CTRun>();
                    let mut positions = vec![CGPoint::ZERO; run.glyph_count() as usize];
                    run.positions(WHOLE_RUN, NonNull::from(&mut positions[0]));
                    arrays += usize::from(!run.positions_ptr().is_null());
                    let copied = first_of(run, std::ptr::null());
                    (positions, copied, first_position(run))
                };
                assert_eq!((copied, own), (positions[0], positions[0]), "{text:?}, {i}");
            }
        }
        assert!(arrays > 0, "no run had an array of its own");
    }

    /// Measuring only the runs a stretch starts and ends in gives what all of
    /// its runs give, and lines with right-to-left runs are left to the
    /// caller.
    #[test]
    fn a_stretch_goes_as_far_as_its_runs() {
        let line = |text: &str| {
            let whole = 0..text.encode_utf16().count();
            let string = in_system_font(text, "zh-Hans", std::slice::from_ref(&whole), None);
            // SAFETY: a valid attributed string.
            unsafe { CTLine::with_attributed_string(&string) }
        };
        for text in [
            "复测120hz的AVATAR",
            "hz",
            "120😀中e\u{301}a\u{308}",
            "中👩‍👩‍👧ภาษาไทยที่hz中",
        ] {
            let line = line(text);
            let length = text.encode_utf16().count() as CFIndex;
            // SAFETY: a valid line; the secondary offset may be null.
            let caret = |i| 5.0 + unsafe { line.offset_for_string_index(i, std::ptr::null_mut()) };
            for a in 0..length {
                for b in a + 1..=length {
                    let (mut from, mut to) = (CGFloat::INFINITY, CGFloat::NEG_INFINITY);
                    for (first, width, space, range) in runs(&line).1 {
                        let left = 5.0 + first - space;
                        let end = range.location + range.length;
                        if a.max(range.location) >= b.min(end) {
                            continue;
                        }
                        for x in [
                            if a <= range.location { left } else { caret(a) },
                            if b >= end { left + width } else { caret(b) },
                        ] {
                            (from, to) = (from.min(x), to.max(x));
                        }
                    }
                    let got =
                        left_to_right_extent(&line, 5.0, (a, b), false).expect("left to right");
                    assert!(
                        (got.0 - from).abs() < 1e-6 && (got.1 - to).abs() < 1e-6,
                        "{text:?} {a}..{b}: {got:?}, not {from}..{to}"
                    );
                }
            }
            assert_eq!(
                left_to_right_extent(&line, 5.0, (length, length), false),
                None
            );
        }
        assert_eq!(
            left_to_right_extent(&line("中hz שלום"), 0.0, (0, 3), false),
            None
        );
    }

    /// In a justified line the advances of a run's glyphs do not add up to
    /// its width: it still starts at its first glyph.
    #[test]
    fn a_justified_run_has_no_space_for_being_wider_than_its_glyphs() {
        for text in [
            "e\u{301}a\u{308}e\u{301}a\u{308}क्षत्रियAPI",
            "中文 API क्षत्रिय 中文，한국 ไทยที่",
        ] {
            let whole = 0..text.encode_utf16().count();
            let string = in_system_font(text, "en", std::slice::from_ref(&whole), None);
            // SAFETY: a valid attributed string.
            let line = unsafe { CTLine::with_attributed_string(&string) };
            let width = line_width(&line) + 30.0;
            // SAFETY: a valid line.
            let line = unsafe { line.justified_line(1.0, width) }.expect("justified");
            let mut off = 0.0_f64;
            let (all, places) = runs(&line);
            for (i, (first, width, space, _)) in places.into_iter().enumerate() {
                // SAFETY: a run of the line, and a buffer of its glyph count.
                let advances = unsafe {
                    let run = &*all.value_at_index(i as CFIndex).cast::<CTRun>();
                    let mut advances = vec![CGSize::ZERO; run.glyph_count() as usize];
                    let buffer = NonNull::new(advances.as_mut_ptr()).expect("a buffer");
                    run.advances(WHOLE, buffer);
                    advances
                };
                let glyphs: CGFloat = advances.iter().map(|a| a.width).sum();
                off = off.max((width - glyphs).abs());
                assert_eq!(space, 0.0, "{text:?}: the run at {first}");
            }
            assert!(off > 0.1, "{text:?}: every run is as wide as its glyphs");
        }
    }

    /// Justified, a run can be wider than its advances, start apart from the
    /// run before it, or have a last glyph wider than its advance, and still
    /// have no space: in each of these lines, the run at an offset has all
    /// but one of the signs of a space.
    #[test]
    fn a_justified_run_with_some_signs_of_a_space_has_none() {
        for (text, width, at) in [
            ("👩‍👩‍👧设定", 50.0, 0),
            (" e\u{301}a\u{308}👩‍👩‍👧「かな」", 113.0, 5),
            ("😀\u{202e}ab中\u{202c}\u{202e}ab中\u{202c}", 104.0, 2),
        ] {
            let whole = 0..text.encode_utf16().count();
            let string = in_system_font(text, "yue", std::slice::from_ref(&whole), None);
            // SAFETY: a valid attributed string.
            let line = unsafe { CTLine::with_attributed_string(&string) };
            // SAFETY: a valid line.
            let line = unsafe { line.justified_line(1.0, width) }.expect("justified");
            let places = runs(&line).1;
            let run = places.iter().find(|(.., range)| range.location == at);
            let (first, _, space, _) = run.expect("a run at the offset");
            assert_eq!(*space, 0.0, "{text:?}: the run at {first}");
        }
    }

    /// Nor does justifying take a space away, though the run can then be
    /// wider than its glyphs and that space.
    #[test]
    fn a_justified_run_keeps_its_space() {
        let text = "中e\u{301}a\u{308}设定效果 ";
        let whole = 0..text.encode_utf16().count();
        let string = in_system_font(text, "yue", std::slice::from_ref(&whole), None);
        // SAFETY: a valid attributed string.
        let line = unsafe { CTLine::with_attributed_string(&string) };
        // SAFETY: a valid line.
        let line = unsafe { line.justified_line(1.0, 93.0) }.expect("justified");
        let places = runs(&line).1;
        let run = places.iter().find(|(.., range)| range.location == 1);
        let (first, _, space, _) = run.expect("a run after the first character");
        let (before, width, ..) = places[0];
        assert!(*space > 1.0, "{space}");
        assert!(
            (first - space - (before + width)).abs() < 0.001,
            "{first} - {space}"
        );
    }

    /// The space an underline has is the one its run has when asked for
    /// alone, whether or not the run before it is underlined.
    #[test]
    fn an_underlined_run_has_its_space_after_any_run() {
        let text = "中hz中hz，中hz「かな」hz";
        let length = text.encode_utf16().count();
        let whole = 0..length;
        let yes = objc2_core_foundation::CFBoolean::new(true);
        let mut spaced = [0; 2];
        // Which of every six characters are underlined.
        for six in 0..64_u32 {
            let string = in_system_font(text, "yue", std::slice::from_ref(&whole), None);
            for i in (0..length).filter(|i| six >> (i % 6) & 1 == 1) {
                let one = CFRange {
                    location: i as CFIndex,
                    length: 1,
                };
                // SAFETY: a range within the string, and a value of the type
                // the text engines set.
                unsafe {
                    CFMutableAttributedString::set_attribute(
                        Some(&string),
                        one,
                        Some(underline_key()),
                        Some(yes.as_ref()),
                    );
                }
            }
            // SAFETY: a valid attributed string.
            let line = unsafe { CTLine::with_attributed_string(&string) };
            let underlines = line_underlines(&line);
            let (_, places) = runs(&line);
            assert_eq!(underlines.len(), places.len());
            for (i, (u, (first, _, space, _))) in underlines.iter().zip(&places).enumerate() {
                let Some(u) = u else { continue };
                assert_eq!(u.space, *space, "{six:06b}: the run at {first}");
                if *space > 1.0 {
                    spaced[usize::from(i > 0 && underlines[i - 1].is_some())] += 1;
                }
            }
        }
        assert!(spaced.iter().all(|n| *n > 0), "{spaced:?}");
    }

    /// A text of `parts`, each in a span of its own with its background's
    /// node (0: none), its kern and its font size, and the line of it, in
    /// `language` and all underlined, its runs split as the text engines do.
    fn in_spans(
        language: &str,
        parts: &[(&str, u32, CGFloat, CGFloat)],
    ) -> (AttributedText, CFRetained<CTLine>) {
        let all: String = parts.iter().map(|(part, ..)| *part).collect();
        let whole = 0..all.encode_utf16().count();
        let string = in_system_font(&all, language, std::slice::from_ref(&whole), None);
        let mut text = AttributedText::default();
        for &(part, node, kern, size) in parts {
            let start = text.len_utf16();
            // The same look for all: only the node tells them apart.
            let background = nsh_core::TextBackground {
                color: nsh_core::Color(0x0000_00ff),
                radius: Points(4.0),
                node,
                top: Points::ZERO,
                bottom: Points::ZERO,
            };
            let style = ResolvedTextStyle {
                background: (node > 0).then_some(background),
                ..Default::default()
            };
            text.push(part, style);
            let range = CFRange {
                location: start as CFIndex,
                length: (text.len_utf16() - start) as CFIndex,
            };
            let set = |key, value: &CFType| {
                // SAFETY: a range within the string, and a value of the type
                // the text engines and CoreText have for the key.
                unsafe {
                    CFMutableAttributedString::set_attribute(
                        Some(&string),
                        range,
                        Some(key),
                        Some(value),
                    );
                }
            };
            let yes = objc2_core_foundation::CFBoolean::new(true);
            set(underline_key(), yes.as_ref());
            set(background_key(), CFNumber::new_i64(node.into()).as_ref());
            // As any other look does, this makes a run of it.
            let part = CFString::from_static_str("part");
            set(&part, CFNumber::new_i64(start as i64).as_ref());
            // SAFETY: immutable CoreText constants, no language, which is
            // allowed, and no matrix.
            unsafe {
                if kern != 0.0 {
                    set(kCTKernAttributeName, CFNumber::new_f64(kern).as_ref());
                }
                let font = CTFont::new_ui_font_for_language(CTFontUIFontType::System, size, None)
                    .expect("the system font");
                set(kCTFontAttributeName, font.as_ref());
            }
        }
        // SAFETY: a valid attributed string.
        (text, unsafe { CTLine::with_attributed_string(&string) })
    }

    /// Lines with backgrounds whose runs each go further than the one before.
    fn lines_in_order() -> Vec<(AttributedText, CFRetained<CTLine>)> {
        let mixed = "中|hz|中文|120|，中|App|「かな」|hz|中";
        let bidi = "שלום |中|hz|中 |مرحبا |120|中|ab|中";
        let nodes: [[u32; 9]; 6] = [
            [1; 9],
            [1, 2, 3, 4, 5, 6, 7, 8, 9],
            [1, 1, 2, 2, 2, 3, 3, 3, 3],
            [0, 1, 0, 2, 0, 3, 0, 4, 0],
            // One that goes on after another, and after none.
            [1, 1, 1, 2, 1, 1, 1, 0, 1],
            [0, 0, 1, 1, 1, 1, 1, 0, 0],
        ];
        let mut lines = Vec::new();
        for parts in [mixed, bidi] {
            for nodes in nodes {
                let spans = parts.split('|').zip(nodes).map(|(p, n)| (p, n, 0.0, 14.0));
                lines.push(in_spans("zh-Hans", &spans.collect::<Vec<_>>()));
            }
        }
        lines
    }

    /// Lines with a background where a letter spacing far below zero takes a
    /// run of right-to-left text back behind the ones before it.
    fn lines_out_of_order() -> Vec<(AttributedText, CFRetained<CTLine>)> {
        let word = ("مرحبا", 1, -30.0, 14.0);
        let long = "中文".repeat(12);
        let after = [("中", 1), ("hz", 1), ("中文", 1)].map(|(p, n)| (p, n, 0.0, 14.0));
        let [han, latin, two] = after;
        let plain = (&*long, 0, 0.0, 14.0);
        let full = (&*long, 1, 0.0, 14.0);
        let hebrew = ("שלום", 1, 0.0, 14.0);
        vec![
            // The last run of the background ends before the others.
            in_spans("zh-Hans", &[han, latin, two, word, plain]),
            // One between starts before the first, and so does the last.
            in_spans("zh-Hans", &[plain, latin, word, han, two]),
            // The last is where it would be, past a long one.
            in_spans("zh-Hans", &[plain, latin, word, full, two]),
            // It is the last run of the line, which alone ends before another.
            in_spans("zh-Hans", &[full, latin, han, latin, two, word]),
            // It is the first, right to left, and alone starts after another.
            in_spans("zh-Hans", &[hebrew, full, latin, han, latin, word]),
        ]
    }

    /// The boxes of the backgrounds on `line`: their nodes, and from where to
    /// where they go.
    fn boxes(text: &AttributedText, line: &CTLine) -> Vec<(u32, CGFloat, CGFloat)> {
        let origin = CGPoint::new(5.0, 3.0);
        let mut boxes = Vec::new();
        background_boxes(text, [(line, origin)], |y, b| {
            assert_eq!(y, origin.y);
            let left = CGFloat::from(b.x.0) - origin.x;
            boxes.push((b.background.node, left, left + CGFloat::from(b.width.0)));
        });
        boxes
    }

    /// Whether both have the same boxes, up to rounding.
    fn same_boxes(a: &[(u32, CGFloat, CGFloat)], b: &[(u32, CGFloat, CGFloat)]) -> bool {
        a.len() == b.len()
            && a.iter()
                .zip(b)
                .all(|(a, b)| a.0 == b.0 && (a.1 - b.1).abs() < 0.001 && (a.2 - b.2).abs() < 0.001)
    }

    /// A background goes as far as the runs that share it, from the space
    /// before the first one on. Spans that look the same have one each, and
    /// so has one span where others stand in between.
    #[test]
    fn a_background_goes_as_far_as_its_runs() {
        let (mut most, mut before, mut after) = (0, 0, 0);
        let lines = [lines_in_order(), lines_out_of_order()].concat();
        for (i, (text, line)) in lines.iter().enumerate() {
            let places: Vec<_> = runs(line)
                .1
                .into_iter()
                .map(|(first, width, space, range)| {
                    let background = text.background_at(range.location as u32);
                    let left = first - space;
                    (background.map(|b| b.node), left, left + width)
                })
                .collect();
            let want: Vec<_> = places
                .chunk_by(|a, b| a.0 == b.0)
                .filter_map(|runs| {
                    let node = runs[0].0?;
                    let left = runs.iter().map(|r| r.1).reduce(CGFloat::min)?;
                    let right = runs.iter().map(|r| r.2).reduce(CGFloat::max)?;
                    most = most.max(runs.len());
                    before += usize::from(left < runs[0].1 - 1.0);
                    after += usize::from(right > runs[runs.len() - 1].2 + 1.0);
                    Some((node, left.max(0.0), right.min(line_width(line))))
                })
                .collect();
            let got = boxes(text, line);
            assert!(same_boxes(&got, &want), "line {i}: {got:?}, not {want:?}");
        }
        assert!(most > 4, "no background has more than {most} runs");
        assert!(before > 0 && after > 0, "{before} and {after} go back");
    }

    /// The boxes [`boxes`] has for `text` in a left-to-right `line` whose
    /// backgrounds go from caret to caret. After a word right to left there are
    /// two: the line goes on at the one further right.
    fn between_carets(text: &AttributedText, line: &CTLine) -> Vec<(u32, CGFloat, CGFloat)> {
        let caret = |i| {
            let mut other = 0.0;
            // SAFETY: a valid line, and an out pointer to a live number.
            let one = unsafe { line.offset_for_string_index(i, &mut other) };
            one.max(other)
        };
        let mut start = 0;
        let spans = text.spans.iter().filter_map(|span| {
            let from = std::mem::replace(&mut start, span.end);
            let node = span.style.background?.node;
            Some((node, caret(from as CFIndex), caret(span.end as CFIndex)))
        });
        spans.collect()
    }

    /// A few words with a background in a sentence: they start at the caret
    /// before them, whatever they start with, and end at the one after. So do
    /// the words around them, if they have one too.
    #[test]
    fn a_short_background_goes_from_caret_to_caret() {
        for (parts, spaced) in [
            (&["中", "hz中ab", "中"][..], true),
            (&["中", "hz中", "中"], true),
            (&["中", "hz שלום", "中"], true),
            (&["复测", "120hz的AVATAR效果", "和"], true),
            (&["中", "hz中ab", "中", "hz中ab", "中", "hz中ab"], true),
            (&["hz", "中hz中", "hz"], false),
            (&["see ", "hz", " now"], false),
        ] {
            for all in [false, true] {
                let node = |i: u32| if all || i % 2 == 1 { i + 1 } else { 0 };
                let spans: Vec<_> = (parts.iter().zip(0..))
                    .map(|(part, i)| (*part, node(i), 0.0, 14.0))
                    .collect();
                let (text, line) = in_spans("zh-Hans", &spans);
                let (got, want) = (boxes(&text, &line), between_carets(&text, &line));
                assert!(same_boxes(&got, &want), "{parts:?}: {got:?}, not {want:?}");
                let (_, places) = runs(&line);
                let at = parts[0].encode_utf16().count() as CFIndex;
                let run = places.iter().find(|(.., range)| range.location == at);
                let space = run.expect("a run where the background starts").2;
                assert_eq!(space > 1.0, spaced, "{parts:?}: a space of {space}");
            }
        }
    }

    /// Nothing before the first run of a line tells where it starts. A quote
    /// has a space before it there too, which its background covers. The
    /// whitespace at the end of a right-to-left line hangs before the line's
    /// start, and its background is not drawn.
    #[test]
    fn a_background_at_the_start_of_a_line_starts_with_it() {
        for (parts, hangs) in [
            (["「かな」", "中"], false),
            (["“a”", "中"], false),
            (["שלום", " "], true),
        ] {
            let spans = [(parts[0], 1, 0.0, 14.0), (parts[1], 2, 0.0, 14.0)];
            let (text, line) = in_spans("zh-Hans", &spans);
            // SAFETY: a valid line.
            let all = unsafe { line.glyph_runs() };
            // SAFETY: a run of the line, which has a glyph.
            let first = unsafe { first_position(&*all.value_at_index(0).cast::<CTRun>()) };
            assert!(first.x.abs() > 0.1, "{parts:?} starts at {}", first.x);
            let got = boxes(&text, &line);
            if hangs {
                let width = trimmed_line_width(&line);
                let want = [(1, 0.0, width)];
                assert!(same_boxes(&got, &want), "{parts:?}: {got:?}, not {want:?}");
            } else {
                let want = between_carets(&text, &line);
                assert!(same_boxes(&got, &want), "{parts:?}: {got:?}, not {want:?}");
            }
        }
    }

    /// `parts` in one line, each with a background of its own, and the one at
    /// `slanted` in a slanted font and raised.
    fn with_a_raised_part(
        language: &str,
        parts: &[&str],
        slanted: usize,
        raised: CGFloat,
    ) -> (AttributedText, CFRetained<CTLine>) {
        let spans: Vec<_> = (parts.iter().zip(1..))
            .map(|(part, node)| (*part, node, 0.0, 14.0))
            .collect();
        let (text, _) = in_spans(language, &spans);
        let whole = 0..text.len_utf16() as usize;
        let string = in_system_font(&text.text, language, std::slice::from_ref(&whole), None);
        let name = CFString::from_static_str("PingFang SC");
        // SAFETY: a font by name; no matrix.
        let font = unsafe { CTFont::with_name(&name, 14.0, std::ptr::null()) };
        let font = oblique(&font);
        let mut start = 0;
        for (i, span) in text.spans.iter().enumerate() {
            let location = std::mem::replace(&mut start, span.end as CFIndex);
            let length = start - location;
            let set = |key, value: &CFType| {
                let range = CFRange { location, length };
                // SAFETY: a range within the string, and a value of the type
                // CoreText has for the key.
                unsafe {
                    CFMutableAttributedString::set_attribute(
                        Some(&string),
                        range,
                        Some(key),
                        Some(value),
                    );
                }
            };
            // As any other look does, this makes a run of it.
            let part = CFString::from_static_str("part");
            set(&part, CFNumber::new_i64(i as i64).as_ref());
            if i == slanted {
                // SAFETY: immutable CoreText constants.
                unsafe {
                    set(kCTFontAttributeName, font.as_ref());
                    let raised = CFNumber::new_f64(raised);
                    let key = objc2_core_text::kCTBaselineOffsetAttributeName;
                    set(key, raised.as_ref());
                }
            }
        }
        // SAFETY: a valid attributed string.
        (text, unsafe { CTLine::with_attributed_string(&string) })
    }

    /// CoreText has a raised glyph of a slanted font aside of where it draws
    /// it. Its background starts at the caret all the same, and so do those
    /// after it on the line.
    #[test]
    fn a_raised_slanted_background_goes_from_caret_to_caret() {
        for raised in [5.0, -3.0] {
            for slanted in 0..3 {
                let parts = ["中文", "复测", "国家"];
                let (text, line) = with_a_raised_part("zh-Hans", &parts, slanted, raised);
                let (_, places) = runs(&line);
                let want = between_carets(&text, &line);
                let aside = places[slanted].0 - want[slanted].1;
                assert!(aside.abs() > 0.5, "{raised}: aside by {aside}");
                let got = boxes(&text, &line);
                assert!(
                    same_boxes(&got, &want),
                    "{slanted} by {raised}: {got:?}, not {want:?}"
                );
                // It goes up with its text.
                let top = |raised| {
                    let (text, line) = with_a_raised_part("zh-Hans", &parts, slanted, raised);
                    let mut tops = Vec::new();
                    background_boxes(&text, [(&*line, CGPoint::ZERO)], |_, b| {
                        tops.push((b.ascent.0, b.descent.0));
                    });
                    tops[slanted]
                };
                let (up, level) = (top(raised), top(0.0));
                let moved = (up.0 - level.0, level.1 - up.1);
                let raised = raised as f32;
                let near = |by: f32| (by - raised).abs() < 0.001;
                assert!(near(moved.0) && near(moved.1), "{raised}: {moved:?}");
            }
        }
    }

    /// A run right to left does not always end where the next one starts: in
    /// a justified line, one of slanted raised text can be wider than that.
    #[test]
    fn a_background_after_right_to_left_text_starts_at_its_caret() {
        for raised in [5.0, -3.0] {
            let parts = ["\u{202e}b中\u{202c}", "\u{200f}", "中"];
            let (text, line) = with_a_raised_part("ja", &parts, 0, raised);
            // SAFETY: a valid line.
            let line = unsafe { line.justified_line(1.0, line_width(&line) + 20.0) };
            let line = line.expect("a justified line");
            let (_, places) = runs(&line);
            let (first, _, _, range) = places[places.len() - 1];
            // SAFETY: a valid line; the secondary offset may be null.
            let end =
                unsafe { line.offset_for_string_index(range.location + 1, std::ptr::null_mut()) };
            let got = boxes(&text, &line);
            let want = (3, first, end);
            let last = got.last().expect("a background");
            assert!(
                same_boxes(&[*last], &[want]),
                "{raised}: {last:?}, not {want:?}"
            );
            let before = got[got.len() - 2];
            assert!(
                before.2 > first + 0.5,
                "{raised}: {before:?} ends before {first}"
            );
        }
    }

    /// A letter spacing far below zero can leave a run no width but for
    /// rounding: it stays before the one after it, whose background would be
    /// in two with this one in between.
    #[test]
    fn a_run_of_no_width_does_not_split_a_background() {
        let spans = [
            ("国家中文", 2, -30.0, 14.0),
            ("i", 1, -30.0, 14.0),
            ("中a", 1, 0.0, 14.0),
        ];
        let (text, line) = in_spans("ja", &spans);
        let (_, places) = runs(&line);
        let width = places[0].1;
        assert!(width != 0.0 && same_place(width, 0.0), "{width}");
        let mut got = Vec::new();
        // At 0, where the least rounding counts.
        background_boxes(&text, [(&*line, CGPoint::ZERO)], |_, b| {
            got.push((b.background.node, b.x.0, b.width.0));
        });
        assert_eq!(got, [(1, 0.0, line_width(&line) as f32)]);
    }

    /// A run whose width says more than its glyphs, as in a justified line,
    /// starts at its glyphs where the one before it ends with its own space: that
    /// one is asked first, with a background or without.
    #[test]
    fn a_run_after_one_with_a_space_has_none_for_being_wider() {
        for node in [0, 1] {
            let spans = [("中文", 0), ("e\u{301}", node), ("e\u{301}", 2), ("中", 0)];
            let spans = spans.map(|(part, node)| (part, node, 0.0, 14.0));
            let (text, line) = in_spans("yue", &spans);
            let wide = line_width(&line) * 1.3;
            // SAFETY: a valid line.
            let line = unsafe { line.justified_line(1.0, wide) }.expect("a justified line");
            // SAFETY: a valid line; the secondary offset may be null.
            let caret = |i| unsafe { line.offset_for_string_index(i, std::ptr::null_mut()) };
            let got = boxes(&text, &line);
            let (_, left, _) = *got.last().expect("a background");
            assert!((left - caret(4)).abs() < 0.001, "{left}, not {}", caret(4));
        }
    }

    /// Two runs in a row with a space before each, as fullwidth commas have
    /// after Hebrew: backgrounds and underlines go from caret to caret, and
    /// meet.
    #[test]
    fn runs_with_a_space_each_meet() {
        let spans = [("שלום", 1), ("，", 2), ("，", 3)].map(|(p, n)| (p, n, 0.0, 14.0));
        let (text, line) = in_spans("zh-Hant", &spans);
        let (_, places) = runs(&line);
        let want: Vec<_> = places
            .iter()
            .map(|(.., range)| {
                // SAFETY: a valid line; the secondary offset may be null.
                let caret = |i| unsafe { line.offset_for_string_index(i, std::ptr::null_mut()) };
                let node = text
                    .background_at(range.location as u32)
                    .map_or(0, |b| b.node);
                // Right to left.
                (
                    node,
                    caret(range.location + range.length),
                    caret(range.location),
                )
            })
            .collect();
        assert_eq!(want.iter().map(|w| w.0).collect::<Vec<_>>(), [3, 2, 1]);
        let got = boxes(&text, &line);
        assert!(same_boxes(&got, &want), "{got:?}, not {want:?}");
        let underlines: Vec<_> = line_underlines(&line)
            .iter()
            .zip(&want)
            .map(|(u, w)| {
                u.map(|u| (w.0, u.left, u.left + u.width))
                    .expect("underlined")
            })
            .collect();
        assert!(
            same_boxes(&underlines, &want),
            "{underlines:?}, not {want:?}"
        );
    }

    /// The same in one background, or after text with none: no run hides the
    /// space of the next one.
    #[test]
    fn runs_with_a_space_each_hide_none() {
        for nodes in [
            [1, 1, 1, 1],
            [0, 1, 1, 1],
            [0, 0, 1, 1],
            [0, 0, 0, 1],
            [0, 1, 0, 1],
        ] {
            for first in ["שלום", "שלום，"] {
                let parts = [first, "，", "，", "，"];
                let spans: Vec<_> = (parts.iter().zip(nodes))
                    .map(|(part, node)| (*part, node, 0.0, 14.0))
                    .collect();
                let (text, line) = in_spans("zh-Hant", &spans);
                // Right to left, a part with a background from its end to its start.
                let (mut at, mut want) = (0, Vec::<(u32, CGFloat, CGFloat)>::new());
                for (part, node) in parts.iter().zip(nodes) {
                    // SAFETY: a valid line; the secondary offset may be null.
                    let caret =
                        |i| unsafe { line.offset_for_string_index(i, std::ptr::null_mut()) };
                    let end = at + part.encode_utf16().count() as CFIndex;
                    match want.last_mut() {
                        Some(last) if last.0 == node => last.1 = caret(end),
                        _ => want.push((node, caret(end), caret(at))),
                    }
                    at = end;
                }
                want.retain(|w| w.0 > 0);
                want.reverse();
                let got = boxes(&text, &line);
                assert!(
                    same_boxes(&got, &want),
                    "{nodes:?} {first}: {got:?}, not {want:?}"
                );
            }
        }
    }

    /// A background is as tall as its tallest text, wherever that stands, and
    /// no taller for an attachment.
    #[test]
    fn a_background_is_as_tall_as_its_text() {
        let spans = [("中", 14.0), ("hz", 30.0), ("中", 14.0)].map(|(p, size)| (p, 1, 0.0, size));
        let (mut text, line) = in_spans("zh-Hans", &spans);
        let height = |text: &AttributedText| {
            let mut height = 0.0;
            background_boxes(text, [(&*line, CGPoint::ZERO)], |_, b| {
                height = b.ascent.0 + b.descent.0;
            });
            height
        };
        let tall = height(&text);
        text.attachments.push(nsh_core::TextAttachment {
            index: 1,
            width: Points(30.0),
            height: Points(30.0),
        });
        let low = height(&text);
        assert!(tall > 30.0 && low > 14.0 && low < 20.0, "{tall} and {low}");
    }

    /// Places are one up to a millionth of a point, on either side.
    #[test]
    fn places_apart_by_rounding_are_one() {
        let mut seed = 7_u64;
        for i in 0..2000 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            // Up to 1% off the limit, at up to 1000 points.
            let part = |bits: u64| (bits & 0xffff) as f64 / 65535.0;
            let (at, off) = (
                part(seed >> 40) * 1000.0,
                1e-6 * (0.99 + part(seed >> 20) * 0.02),
            );
            if (off / 1e-6 - 1.0).abs() < 1e-4 {
                continue;
            }
            let other = if i % 2 == 0 { at + off } else { at - off };
            assert_eq!(same_place(at, other), off < 1e-6, "{at} and {other}");
        }
    }

    /// The glyphs and their places are those of the text without it: the
    /// font's kerning and ligatures, marks and emoji sequences.
    #[test]
    fn the_kern_moves_no_glyph() {
        let glyphs = |text: &str, font: &str, kern: Option<CGFloat>| {
            let string = in_system_font(text, "en", &[], kern);
            let whole = CFRange {
                location: 0,
                length: 0,
            };
            let all = CFRange {
                location: 0,
                length: text.encode_utf16().count() as CFIndex,
            };
            // SAFETY: valid strings, a null matrix is allowed; the buffers
            // hold every glyph of their run.
            unsafe {
                let font = CTFont::with_name(&CFString::from_str(font), 15.0, std::ptr::null());
                CFMutableAttributedString::set_attribute(
                    Some(&string),
                    all,
                    Some(kCTFontAttributeName),
                    Some(font.as_ref()),
                );
                let runs = CTLine::with_attributed_string(&string).glyph_runs();
                let mut found = Vec::new();
                for i in 0..runs.count() {
                    let run = &*runs.value_at_index(i).cast::<CTRun>();
                    let count = run.glyph_count() as usize;
                    let mut glyphs = vec![0; count];
                    let mut places = vec![CGPoint::ZERO; count];
                    if count > 0 {
                        run.glyphs(whole, NonNull::new_unchecked(glyphs.as_mut_ptr()));
                        run.positions(whole, NonNull::new_unchecked(places.as_mut_ptr()));
                    }
                    found.extend(glyphs.into_iter().zip(places));
                }
                found
            }
        };
        for font in [
            "Helvetica Neue",
            "Times New Roman",
            "Hoefler Text",
            "Zapfino",
        ] {
            for text in [
                "中AVATAR To",
                "中office fly的",
                "中e\u{301}a\u{308}葛\u{E0100}",
                "中👩‍👩‍👧👍🏽🇨🇳1️⃣a",
                "中क्षत्रिय ภาษาไทยที่ שָׁלוֹם",
            ] {
                let plain = glyphs(text, font, None);
                let kerned = glyphs(text, font, Some(NO_SPACE_KERN));
                assert_eq!(plain.len(), kerned.len(), "{text:?} in {font}");
                for ((a, at), (b, moved)) in plain.iter().zip(&kerned) {
                    assert_eq!(a, b, "{text:?} in {font}");
                    assert!(
                        (at.x - moved.x).abs() < 0.01 && (at.y - moved.y).abs() < 0.01,
                        "{text:?} in {font}: {at:?}, {moved:?}"
                    );
                }
            }
        }
    }

    /// Whatever the user's languages are, every character is where it is in
    /// a text with the language attribute throughout: no space on either side
    /// of a word, nor inside one, and the font's kerning in place.
    #[test]
    fn english_and_korean_text_has_no_cjk_latin_space() {
        // The x of every UTF-16 offset of `text`, laid out on one line.
        let offsets = |text: &str, language, ranges: &[std::ops::Range<usize>], kern| {
            let string = in_system_font(text, language, ranges, kern);
            // SAFETY: a valid attributed string; the secondary offset may be null.
            unsafe {
                let line = CTLine::with_attributed_string(&string);
                (0..=text.encode_utf16().count())
                    .map(|i| line.offset_for_string_index(i as CFIndex, std::ptr::null_mut()))
                    .collect::<Vec<_>>()
            }
        };
        for language in ["en", "ko"] {
            for text in [
                "你可以复测120hz的效果吗？",
                "NSH框架v1",
                "中 hz foo",
                "中AVATAR的To",
                "中文，foo bar",
                "中文， foo bar 中文 baz",
                "。foo bar 中",
                "「中」 foo bar",
                "かなoffice한국 120中",
                "打开https://example.com/a",
            ] {
                let whole = 0..text.encode_utf16().count();
                let expected = offsets(text, language, std::slice::from_ref(&whole), None);
                let got = offsets(
                    text,
                    language,
                    &language_ranges(text, language),
                    cjk_latin_kern(text, language, &language_ranges(text, language), whole.end),
                );
                for (i, (expected, got)) in expected.iter().zip(&got).enumerate() {
                    assert!(
                        (expected - got).abs() < 0.01,
                        "{text:?} in {language} at {i}: {got}, not {expected}"
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod hard_break_clamp_tests {
    use super::*;

    fn runs_info(line: &CTLine) -> Vec<(CFIndex, CFIndex, bool)> {
        let token: *const CFString = ellipsis_key();
        // SAFETY: valid line.
        unsafe {
            let runs = line.glyph_runs();
            (0..runs.count())
                .map(|i| {
                    let r = &*runs.value_at_index(i).cast::<CTRun>();
                    let sr = r.string_range();
                    (
                        sr.location,
                        sr.location + sr.length,
                        r.attributes().contains_ptr_key(token.cast()),
                    )
                })
                .collect()
        }
    }

    fn attributed(text: &str) -> CFRetained<CFAttributedString> {
        let font_name = CFString::from_str("Helvetica");
        // SAFETY: font by name, no matrix.
        let font = unsafe { CTFont::with_name(&font_name, 16.0, std::ptr::null()) };
        let attrs = CFDictionary::<CFString, CFType>::from_slices(
            // SAFETY: static CoreText key.
            &[unsafe { kCTFontAttributeName }],
            &[font.as_ref()],
        );
        let text = CFString::from_str(text);
        // SAFETY: fresh attributed string with valid attributes.
        unsafe { CFAttributedString::new(None, Some(&text), Some(attrs.as_opaque())) }.unwrap()
    }

    #[test]
    fn clamped_last_line_keeps_offsets_and_bounds_runs() {
        let s = attributed("Line one two three\nSecond para here");
        for width in [200.0, 60.0, 34.0, 20.0] {
            // SAFETY: valid source.
            let ts = unsafe { CTFramesetter::with_attributed_string(&s).typesetter() };
            let (l, _) =
                clamped_last_line(&s, &ts, 13, 0, nsh_core::EllipsizeMode::Tail, 17, width)
                    .unwrap();
            let info = runs_info(&l);
            let tokens = info.iter().filter(|r| r.2).count();
            assert_eq!(tokens, 1, "one token at width {width}: {info:?}");
            for &(a, b, is_token) in &info {
                if !is_token {
                    assert!(
                        a >= 13 && b <= 18,
                        "non-token run out of bounds at {width}: {info:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn clamped_last_line_leaves_soft_wrap_only_text_on_original_path() {
        for text in [
            "The quick brown fox jumps over the lazy dog",
            "The quick brown fox jumps over the lazy dog\n",
            "The quick brown fox jumps over the lazy dog\r\n",
        ] {
            cut_as_a_whole(text);
        }
    }

    fn cut_as_a_whole(text: &str) {
        let s = attributed(text);
        // SAFETY: valid source and framesetter.
        let ts = unsafe { CTFramesetter::with_attributed_string(&s).typesetter() };
        // SAFETY: valid line and range.
        let base = unsafe {
            ts.line(CFRange {
                location: 0,
                length: text.len() as CFIndex,
            })
        };
        let token = unsafe { ellipsis_token(&s, 10) };
        let expected = unsafe {
            base.truncated_line(
                60.0,
                objc2_core_text::CTLineTruncationType::End,
                Some(&token),
            )
        }
        .unwrap();
        let trailing = trailing_whitespace(text);
        let (got, _) = clamped_last_line(
            &s,
            &ts,
            0,
            trailing,
            nsh_core::EllipsizeMode::Tail,
            10,
            60.0,
        )
        .unwrap();
        // SAFETY: valid lines.
        let (w1, w2) = unsafe {
            (
                got.typographic_bounds(
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                ),
                expected.typographic_bounds(
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                ),
            )
        };
        assert!((w1 - w2).abs() < 1e-6, "width {w1} vs {w2}");
        assert_eq!(runs_info(&got), runs_info(&expected), "{text:?}");
        assert!(line_has_ellipsis_token(&got), "{text:?}");
    }

    #[test]
    fn clamped_last_line_strips_space_before_break() {
        let s = attributed("First \nSecond");
        // SAFETY: valid source.
        let ts = unsafe { CTFramesetter::with_attributed_string(&s).typesetter() };
        let (l, _) =
            clamped_last_line(&s, &ts, 0, 0, nsh_core::EllipsizeMode::Tail, 4, 200.0).unwrap();
        for (a, b, is_token) in runs_info(&l) {
            if !is_token {
                assert!(a >= 0 && b <= 5, "space before break drawn: {a}..{b}");
            }
        }
    }

    #[test]
    fn an_empty_cut_line_takes_nothing_of_the_next_paragraph() {
        let s = attributed("First\n\nThird, a paragraph wider than its box");
        // SAFETY: valid source.
        let ts = unsafe { CTFramesetter::with_attributed_string(&s).typesetter() };
        let cut = |ellipsize| clamped_last_line(&s, &ts, 6, 0, ellipsize, 6, 60.0).map(|cut| cut.0);
        let info = runs_info(&cut(nsh_core::EllipsizeMode::Tail).unwrap());
        assert!(info.len() == 1 && info[0].2, "only the ellipsis: {info:?}");
        assert!(cut(nsh_core::EllipsizeMode::Clip).is_none());
    }

    #[test]
    fn segment_content_end_finds_every_mandatory_break_kind() {
        for sep in [
            "\n", "\r", "\r\n", "\u{b}", "\u{c}", "\u{85}", "\u{2028}", "\u{2029}",
        ] {
            let s = attributed(&format!("abc{sep}def"));
            assert_eq!(segment_content_end(&s, 0), 3, "{sep:?}");
            assert_eq!(segment_content_end(&s, 3), 3, "from break {sep:?}");
            let line = |length| CFRange {
                location: 0,
                length,
            };
            let break_end = 3 + sep.encode_utf16().count() as CFIndex;
            assert!(line_ends_at_break(&s, line(break_end)), "{sep:?}");
            assert!(!line_ends_at_break(&s, line(3)), "before {sep:?}");
        }
        let plain = attributed("no breaks here");
        assert_eq!(segment_content_end(&plain, 2), 14);
    }
}

#[cfg(test)]
mod decoration_lines {
    use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGImageAlphaInfo};

    use super::*;

    /// What `draw` paints at `scale`, 60 points wide and 20 tall.
    fn painted(scale: CGFloat, draw: impl FnOnce(&CGContext)) -> Vec<u8> {
        let (w, h) = ((60.0 * scale) as usize, (20.0 * scale) as usize);
        let mut pixels = vec![0u8; w * h * 4];
        let space = CGColorSpace::new_device_rgb().expect("a color space");
        // SAFETY: `pixels` holds `w * h` pixels of 4 bytes, and outlives the
        // context.
        let cx = unsafe {
            CGBitmapContextCreate(
                pixels.as_mut_ptr().cast(),
                w,
                h,
                8,
                w * 4,
                Some(&space),
                CGImageAlphaInfo::PremultipliedLast.0,
            )
        }
        .expect("a bitmap context");
        CGContext::scale_ctm(Some(&cx), scale, scale);
        draw(&cx);
        drop(cx);
        pixels
    }

    /// A solid line is stroked without a path, and has the pixels of one.
    #[test]
    fn a_solid_line_is_that_of_a_path() {
        for scale in [1.0, 2.0, 3.0] {
            for i in 0..40 {
                let at = CGFloat::from(i);
                let (x, y) = (2.0 + at * 0.37, 6.0 + at * 0.19);
                let (width, thickness) = (1.0 + at * 1.03, 0.4 + at * 0.11);
                let color = CGColor::new_srgb(0.2, 0.5, 0.9, if i % 2 == 0 { 1.0 } else { 0.5 });
                let line = painted(scale, |cx| {
                    stroke_decoration(cx, &color, 0, x, y, width, thickness, (x, width));
                });
                let path = painted(scale, |cx| {
                    let c = Some(cx);
                    CGContext::set_stroke_color_with_color(c, Some(&color));
                    CGContext::set_line_width(c, thickness);
                    CGContext::move_to_point(c, x, y);
                    CGContext::add_line_to_point(c, x + width, y);
                    CGContext::stroke_path(c);
                });
                assert!(
                    path.iter().any(|&p| p > 0) && line == path,
                    "{i} at {scale}"
                );
            }
        }
    }
}
