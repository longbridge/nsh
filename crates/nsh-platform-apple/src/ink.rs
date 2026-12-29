//! How far the glyphs of a text reach below the box a fixed `lineHeight`
//! gives it, for the macOS and iOS text engines: a text that stays inside
//! needs no room below, and finding that out must cost it nothing.

use std::{
    ptr::NonNull,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicU32, Ordering},
    },
};

use nsh_core::{AttributedText, ResolvedTextStyle};
use objc2_core_foundation::{
    CFDictionary, CFIndex, CFRange, CFRetained, CFString, CFType, CGFloat, CGPoint, CGRect,
};
use objc2_core_text::{
    CTFont, CTFontOrientation, CTLine, CTLineBoundsOptions, CTRun, CTRunStatus,
    kCTFontAttributeName, kCTRunDelegateAttributeName,
};
use rustc_hash::FxHashMap;

use crate::generations::Generations;

/// The most glyphs of one font that are remembered; past it they are measured
/// again, as they come. Only the lines that may pass their box ask, so even a
/// long Chinese document has fewer.
const MOST_GLYPHS: usize = 1024;

/// How far below the baseline each glyph of a font ends, measured once
/// (negative: above it; negative infinity: it draws nothing).
struct FontInk {
    /// Its size, weight, axes and slant are its own: another size is another
    /// font, whose optical size may draw its glyphs otherwise.
    font: CFRetained<CTFont>,
    /// By ASCII character, the bits of an `f32` (NaN: not measured, infinity:
    /// not in the font). Read without a lock by every thread that prepares
    /// texts; two that measure one character at once store the same.
    ascii: [AtomicU32; 128],
    glyphs: Mutex<FxHashMap<u16, f32>>,
}

// SAFETY: a `CTFont` is immutable, and CoreText allows any thread to use it.
unsafe impl Send for FontInk {}
// SAFETY: as above; the rest is atomic or behind a lock.
unsafe impl Sync for FontInk {}

impl FontInk {
    fn new(font: &CTFont) -> Self {
        FontInk {
            // SAFETY: a live font.
            font: unsafe { CFRetained::retain(NonNull::from(font)) },
            ascii: [const { AtomicU32::new(f32::NAN.to_bits()) }; 128],
            glyphs: Mutex::default(),
        }
    }

    /// Measures `glyphs` into `inks`, as many.
    fn measure(&self, glyphs: &[u16], inks: &mut [f32]) {
        let mut boxes = [CGRect::ZERO; 128];
        assert!(glyphs.len() <= boxes.len());
        let Some(first) = glyphs.first() else {
            return;
        };
        // SAFETY: `glyphs.len()` glyphs, and room for as many boxes.
        unsafe {
            self.font.bounding_rects_for_glyphs(
                CTFontOrientation::Horizontal,
                NonNull::from(first),
                boxes.as_mut_ptr(),
                glyphs.len() as CFIndex,
            );
        }
        for (ink, b) in inks.iter_mut().zip(&boxes) {
            *ink = if b.size.height > 0.0 {
                -b.origin.y as f32
            } else {
                f32::NEG_INFINITY
            };
        }
    }

    /// How far the ASCII character `c` of `text` reaches (infinity: the font
    /// lacks it). The first one asked for that was not measured has all of
    /// `text` measured.
    fn ascii(&self, c: u8, text: &str) -> f32 {
        // Breaks, tabs and spaces draw nothing.
        if !c.is_ascii_graphic() {
            return f32::NEG_INFINITY;
        }
        let ink = |c: u8| f32::from_bits(self.ascii[usize::from(c)].load(Ordering::Relaxed));
        if ink(c).is_nan() {
            self.measure_ascii(text);
        }
        ink(c)
    }

    /// Measures the ASCII characters of `text` that were not yet.
    fn measure_ascii(&self, text: &str) {
        let (mut chars, mut n, mut taken) = ([0u16; 128], 0, 0u128);
        for c in text.bytes().filter(u8::is_ascii_graphic) {
            let ink = self.ascii[usize::from(c)].load(Ordering::Relaxed);
            if f32::from_bits(ink).is_nan() && taken & (1 << c) == 0 {
                taken |= 1 << c;
                chars[n] = u16::from(c);
                n += 1;
            }
        }
        let (mut glyphs, mut inks) = ([0u16; 128], [0.0; 128]);
        // SAFETY: `n` characters, and room for as many glyphs.
        unsafe {
            self.font.glyphs_for_characters(
                NonNull::from(&mut chars).cast(),
                NonNull::from(&mut glyphs).cast(),
                n as CFIndex,
            );
        }
        self.measure(&glyphs[..n], &mut inks[..n]);
        for i in 0..n {
            let ink = if glyphs[i] == 0 {
                f32::INFINITY
            } else {
                inks[i]
            };
            self.ascii[usize::from(chars[i])].store(ink.to_bits(), Ordering::Relaxed);
        }
    }
}

/// The glyphs' descents of the fonts in use, two generations of 64
/// ([`Generations`]), as the engines keep the fonts themselves. Behind locks:
/// texts are prepared on several threads.
#[derive(Default)]
pub struct InkDescents {
    fonts: Mutex<Generations<usize, Arc<FontInk>, 64>>,
    /// [`Self::cjk_steps_evenly`].
    even: OnceLock<bool>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl InkDescents {
    fn font(&self, font: &CTFont) -> Arc<FontInk> {
        // By address: the entry keeps the font, so no other one takes it.
        lock(&self.fonts).get_or_insert_with(std::ptr::from_ref(font) as usize, || {
            Arc::new(FontInk::new(font))
        })
    }

    /// Forgets every font.
    pub fn clear(&self) {
        lock(&self.fonts).clear();
    }

    /// Whether the fonts the system takes Chinese and Japanese from for
    /// `font`, its own, leave no gap between lines ([`line_gap`]). That depends
    /// on the languages of its user, not on the size or weight, so it is asked
    /// once: with Korean first, they come from one that leaves a gap.
    fn cjk_steps_evenly(&self, font: &CTFont) -> bool {
        *self.even.get_or_init(|| {
            ["\u{56FD}", "\u{30AB}", "\u{3002}", "\u{FF0C}"]
                .iter()
                .all(|c| {
                    let all = CFRange {
                        location: 0,
                        length: 1,
                    };
                    // SAFETY: the range of the string's one character.
                    let font = unsafe { font.for_string(&CFString::from_str(c), all) };
                    line_gap(&font) == 0.0
                })
        })
    }

    /// How far down the glyphs of `line` end once drawn, if it has any to draw,
    /// with its baseline at `baseline`. A glyph between two device pixels
    /// (`scale` per point), by its line's baseline or its own place on it (a
    /// combining mark's), is drawn at the lower one, as CoreGraphics does.
    fn line(&self, line: &CTLine, baseline: CGFloat, scale: CGFloat) -> Option<CGFloat> {
        #[cfg(test)]
        LINES_READ.with(|n| n.set(n.get() + 1));
        // One an `f32` left a hair past its pixel is on it.
        let drawn = |y: CGFloat| ((baseline - y) * scale - 1e-3).ceil() / scale;
        // Which of its glyphs are between pixels is not known: room for one.
        let outlines = || Some(drawn(0.0) + path_ink(line)? + 1.0 / scale);
        let mut most = f64::NEG_INFINITY;
        // SAFETY: the line's own runs (CTRuns) and their attributes, and
        // buffers of each run's glyph count.
        unsafe {
            let runs = line.glyph_runs();
            for i in 0..runs.count() {
                let run = &*runs.value_at_index(i).cast::<CTRun>();
                let count = run.glyph_count();
                if count <= 0 {
                    continue;
                }
                if run.status().contains(CTRunStatus::HasNonIdentityMatrix) {
                    // A synthesized slant (`core_text::oblique`) leaves
                    // heights as they are.
                    let m = run.text_matrix();
                    if (m.b, m.d, m.ty) != (0.0, 1.0, 0.0) {
                        return outlines();
                    }
                }
                let attributes = run.attributes();
                let attributes: &CFDictionary<CFString, CFType> = attributes.cast_unchecked();
                // An attachment's placeholder.
                if attributes.get(kCTRunDelegateAttributeName).is_some() {
                    continue;
                }
                let Some(font) = attributes
                    .get(kCTFontAttributeName)
                    .and_then(|f| f.downcast::<CTFont>().ok())
                else {
                    return outlines();
                };
                let all = CFRange {
                    location: 0,
                    length: 0,
                };
                let (mut glyph_buffer, mut position_buffer) = (Vec::new(), Vec::new());
                let mut glyphs = run.glyphs_ptr();
                if glyphs.is_null() {
                    glyph_buffer.resize(count as usize, 0u16);
                    run.glyphs(all, NonNull::new_unchecked(glyph_buffer.as_mut_ptr()));
                    glyphs = glyph_buffer.as_ptr();
                }
                let mut positions = run.positions_ptr();
                if positions.is_null() {
                    position_buffer.resize(count as usize, CGPoint::ZERO);
                    run.positions(all, NonNull::new_unchecked(position_buffer.as_mut_ptr()));
                    positions = position_buffer.as_ptr();
                }
                let font = self.font(&font);
                let mut known = lock(&font.glyphs);
                for k in 0..count as usize {
                    let glyph = *glyphs.add(k);
                    let ink = known.get(&glyph).copied().unwrap_or_else(|| {
                        let mut ink = [0.0];
                        font.measure(&[glyph], &mut ink);
                        if known.len() >= MOST_GLYPHS {
                            known.clear();
                        }
                        known.insert(glyph, ink[0]);
                        ink[0]
                    });
                    most = most.max(drawn((*positions.add(k)).y) + f64::from(ink));
                }
            }
        }
        most.is_finite().then_some(most)
    }
}

/// How far below its baseline the glyphs of `line` end (negative: above it),
/// read from their outlines, if it has any to draw.
fn path_ink(line: &CTLine) -> Option<CGFloat> {
    // SAFETY: a valid line.
    let ink = unsafe { line.bounds_with_options(CTLineBoundsOptions::UseGlyphPathBounds) };
    // Null bounds, at infinity, or empty ones: spaces alone.
    (ink.origin.y.is_finite() && ink.size.height > 0.0).then_some(-ink.origin.y)
}

#[cfg(test)]
thread_local! {
    /// How many lines had their glyphs read on this thread.
    static LINES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The gap `font` asks for between lines. CoreText adds it below every line
/// even of a fixed height, so each further line is lower in its box.
fn line_gap(font: &CTFont) -> CGFloat {
    // SAFETY: a valid font.
    unsafe { font.leading() }
}

/// Whether the system takes `c` from its Korean font, which has a
/// [`line_gap`].
fn is_hangul(c: char) -> bool {
    matches!(c, '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}' | '\u{A960}'..='\u{A97F}' | '\u{AC00}'..='\u{D7FF}')
}

/// How far a Chinese or Japanese character reaches below the baseline
/// at most, in sizes of its font, in every font the system font takes it from
/// up to [`HEAVIEST`]. Measured over all of each range, in all weights,
/// languages and optical sizes: 0.1177, 0.0977, 0.1240 and 0.1907;
/// `the_system_fonts_cjk_keeps_its_bounds` checks the running system's.
fn cjk_reach(c: char) -> Option<f32> {
    match c {
        '\u{3000}' => Some(0.0),
        '\u{3001}'..='\u{3002}' => Some(0.12),
        // Three rare ones come from fonts with a `line_gap`: ゟ, ゠ and ヿ.
        '\u{3041}'..='\u{309E}' | '\u{30A1}'..='\u{30FE}' => Some(0.1),
        '\u{4E00}'..='\u{9FFF}' => Some(0.1245),
        // Commas, brackets and the like.
        '\u{FF01}'..='\u{FF20}' => Some(0.195),
        _ => None,
    }
}

/// The heaviest `fontWeight` whose Chinese and Japanese fonts have
/// their baseline where the system font has its own. Heavier ones take
/// characters from fonts that CoreText places lower.
const HEAVIEST: u16 = 700;

/// The furthest the glyphs of `text` can reach below a baseline in the system
/// font and those it falls back to, which reach `descent` and are `size` at
/// most: their descent, which holds the glyphs of Latin, Chinese, Japanese and
/// Korean text, or a quarter of the size for an emoji, which the system draws
/// larger in small text. Glyphs of other scripts can pass it (Thai's lower
/// vowels, `ģ`, a box drawing line), by less than the font's size.
fn glyph_reach(text: &str, descent: CGFloat, size: CGFloat) -> CGFloat {
    let within = |c: char| {
        matches!(
            c,
            '\0'..='\u{B7}'
                | '\u{B9}'..='\u{C6}'
                | '\u{C8}'..='\u{E6}'
                | '\u{E8}'..='\u{FF}'
                | '\u{2010}'..='\u{2016}'
                | '\u{2018}'..='\u{2027}'
                | '\u{2E80}'..='\u{9FFF}'
                | '\u{AC00}'..='\u{D7A3}'
                | '\u{F900}'..='\u{FAFF}'
                | '\u{FF00}'..='\u{FF20}'
                | '\u{20000}'..='\u{3FFFF}'
        )
    };
    let emoji = |c: char| {
        matches!(
            c,
            '\u{200D}' | '\u{FE0F}' | '\u{1F1E6}'..='\u{1F1FF}' | '\u{1F300}'..='\u{1F9FF}'
        )
    };
    if text.is_ascii() || text.chars().all(within) {
        descent
    } else if text.chars().all(|c| within(c) || emoji(c)) {
        descent.max(size / 4.0)
    } else {
        descent.max(size)
    }
}

/// A part of a text in one font.
struct InkSpan<'a> {
    text: &'a str,
    font: CFRetained<CTFont>,
    style: &'a ResolvedTextStyle,
}

impl InkSpan<'_> {
    /// How far its characters reach below the text's baseline, if that is
    /// known before it is typeset.
    fn reach(&self, inks: &InkDescents) -> Option<CGFloat> {
        let style = self.style;
        // Features pick other glyphs than the characters' own.
        if style.font_variant != Default::default()
            || style.font_feature_settings != Default::default()
        {
            return None;
        }
        let system = style.font_family.is_none()
            && style.font_variation_settings == Default::default()
            && style.font_weight <= HEAVIEST;
        let size = style.font_size.0;
        let font = inks.font(&self.font);
        let mut most = f32::NEG_INFINITY;
        if !system && !self.text.is_ascii() {
            return None;
        }
        for c in self.text.chars() {
            most = most.max(if c.is_ascii() {
                font.ascii(c as u8, self.text)
            } else {
                cjk_reach(c)? * size
            });
        }
        if most == f32::INFINITY {
            return None;
        }
        // Nothing drawn reaches nothing.
        let most = if most.is_finite() { most } else { 0.0 };
        Some(CGFloat::from(most - style.baseline_shift.0))
    }
}

/// The lines a fixed `lineHeight` gives a text.
pub struct FixedLine {
    pub height: CGFloat,
    /// The ascent of the strut's font.
    pub strut_ascent: CGFloat,
    /// How far the strut's baseline is below a line's top.
    pub baseline: CGFloat,
    /// Device pixels per point.
    pub scale: CGFloat,
}

impl FixedLine {
    /// Whether `length` is no whole number of device pixels.
    fn between_pixels(&self, length: CGFloat) -> bool {
        let pixels = length * self.scale;
        (pixels - pixels.round()).abs() > 1e-3
    }

    /// The furthest the glyphs of `text` can reach below a baseline, if that
    /// may pass the bottom of a line; 0 when all stay inside. A line with room
    /// for its fonts asks nothing of its characters, and only what neither
    /// says is left to the typeset lines ([`ink_overhang`]).
    pub fn reach_past(
        &self,
        text: &AttributedText,
        inks: &InkDescents,
        font: impl Fn(&ResolvedTextStyle) -> CFRetained<CTFont>,
    ) -> CGFloat {
        let (mut up, mut down, mut size) = (self.strut_ascent, 0.0 as CGFloat, 0.0 as CGFloat);
        let mut raised_between = false;
        let (mut gap, mut named) = (false, false);
        for span in &text.spans {
            let font = font(&span.style);
            let shift = span.style.baseline_shift.0 as CGFloat;
            raised_between |= self.between_pixels(shift);
            gap |= line_gap(&font) > 0.0;
            named |= span.style.font_family.is_some();
            // SAFETY: a valid font.
            let (ascent, descent) = unsafe { (font.ascent(), font.descent()) };
            up = up.max(ascent + shift);
            down = down.max(descent - shift);
            size = size.max(span.style.font_size.0 as CGFloat - shift);
        }
        // A taller span lowers the baseline CoreText gives a line from the
        // strut's.
        let baseline = if up > self.strut_ascent {
            self.baseline
                .max((up + ((self.height - up - down) / 2.0).max(0.0)).round())
        } else {
            self.baseline
        };
        // Glyphs between two pixels are drawn at the lower one.
        let mut slack = 0.0;
        if self.between_pixels(self.height) || raised_between {
            slack += 1.0 / self.scale;
        }
        // The box of lines of a fractional height can end at the pixel above
        // theirs, and CoreText, which places lines by whole points, can have
        // rounded their baseline up.
        if (self.height - self.height.round()).abs() > 1e-3 {
            slack += 1.0 / self.scale + 1.0;
        }
        let attachments = !text.attachments.is_empty();
        let stays = |reach: CGFloat| !attachments && baseline + reach <= self.height + 0.01;
        // A named font can draw its glyphs below the descent it states, as
        // Hiragino Sans does `g`.
        let reach = slack
            + if named {
                down.max(size)
            } else {
                glyph_reach(&text.text, down, size)
            };
        let ascii = text.text.is_ascii();
        // Korean text takes Chinese characters from its own font too.
        gap |= !ascii
            && (text.locale.is_some_and(|l| l.language() == "ko")
                || text.text.chars().any(is_hangul)
                || text
                    .spans
                    .iter()
                    .find(|s| s.style.font_family.is_none())
                    .is_some_and(|s| !inks.cjk_steps_evenly(&font(&s.style))));
        // Where a font leaves a gap, only the typeset lines tell their places.
        if gap {
            return reach;
        }
        // An attachment and some fallback fonts (up to 1.4 of their size tall)
        // lower a baseline too.
        let lowered = !ascii && self.height < size * 1.4;
        if !lowered && stays(reach) {
            return 0.0;
        }
        // The fonts have no room, but most texts have no glyph that needs it.
        match known_reach(text, inks, font).map(|known| known + slack) {
            Some(known) if stays(known) => 0.0,
            // Never 0, which says that no line needs a look.
            Some(known) => known.max(CGFloat::MIN_POSITIVE),
            None => reach,
        }
    }
}

/// How far the characters of `text` reach below a baseline, if every span's
/// are known ([`InkSpan::reach`]).
fn known_reach(
    text: &AttributedText,
    inks: &InkDescents,
    font: impl Fn(&ResolvedTextStyle) -> CFRetained<CTFont>,
) -> Option<CGFloat> {
    let mut most: CGFloat = 0.0;
    // Spans follow each other, in UTF-16 units.
    let (mut at, mut units) = (0, 0);
    for span in &text.spans {
        let start = at;
        for c in text.text[start..].chars() {
            if units >= span.end {
                break;
            }
            units += c.len_utf16() as u32;
            at += c.len_utf8();
        }
        let span = InkSpan {
            text: &text.text[start..at],
            font: font(&span.style),
            style: &span.style,
        };
        most = most.max(span.reach(inks)?);
    }
    (at == text.text.len()).then_some(most)
}

/// How far glyphs reach below the bottom of a box `height` tall (0: none
/// does), whose `lines` of a fixed `line_height` come top down, each with how
/// far its baseline is above that bottom. A line's glyphs are looked at only
/// where `reach` ([`FixedLine::reach_past`]) passes the bottom. Lines past a
/// box too short for them are not counted: it cuts them. `scale` is the screen's
/// device pixels per point.
pub fn ink_overhang<'a>(
    lines: impl IntoIterator<Item = (&'a CTLine, CGFloat)>,
    reach: CGFloat,
    line_height: CGFloat,
    height: CGFloat,
    scale: CGFloat,
    inks: &InkDescents,
) -> CGFloat {
    // Half a line of slack: a box's height is rounded to device pixels.
    lines
        .into_iter()
        .enumerate()
        .take_while(|&(i, _)| (i as CGFloat + 0.5) * line_height <= height)
        .map(|(_, (line, above))| (line, height - above))
        .filter(|&(_, baseline)| (baseline * scale - 1e-3).ceil() / scale + reach > height + 0.01)
        .filter_map(|(line, baseline)| Some(inks.line(line, baseline, scale)? - height))
        .filter(|&over| over > 0.01)
        .fold(0.0, CGFloat::max)
}

#[cfg(test)]
mod tests {
    use nsh_core::Points;
    use objc2_core_foundation::{CFAttributedString, CFNumber};
    use objc2_core_graphics::CGPath;
    use objc2_core_text::{
        CTFontDescriptor, CTFontUIFontType, CTFrame, CTFramesetter, CTParagraphStyle,
        CTParagraphStyleSetting, CTParagraphStyleSpecifier, kCTFontTraitsAttribute,
        kCTFontWeightTrait, kCTLanguageAttributeName, kCTParagraphStyleAttributeName,
    };

    use super::*;

    fn system_font(size: CGFloat, weight: f64) -> CFRetained<CTFont> {
        // SAFETY: CoreText's constructors, with static keys and values of the
        // types they document.
        unsafe {
            let font = CTFont::new_ui_font_for_language(CTFontUIFontType::System, size, None)
                .expect("the system font");
            let traits = CFDictionary::<CFString, CFType>::from_slices(
                &[kCTFontWeightTrait],
                &[CFNumber::new_f64(weight).as_ref()],
            );
            let attributes = CFDictionary::<CFString, CFType>::from_slices(
                &[kCTFontTraitsAttribute],
                &[traits.as_ref()],
            );
            let descriptor: CFRetained<CTFontDescriptor> = font
                .font_descriptor()
                .copy_with_attributes(attributes.as_opaque());
            CTFont::with_font_descriptor(&descriptor, size, std::ptr::null())
        }
    }

    fn named_font(name: &str, size: CGFloat) -> CFRetained<CTFont> {
        // SAFETY: a font by name; no matrix.
        unsafe { CTFont::with_name(&CFString::from_str(name), size, std::ptr::null()) }
    }

    /// `text` in `font`, in `language`, its lines `height` tall (0: natural).
    fn attributed(
        text: &str,
        font: &CTFont,
        language: Option<&str>,
        height: CGFloat,
    ) -> CFRetained<CFAttributedString> {
        let setting = |spec| CTParagraphStyleSetting {
            spec,
            valueSize: size_of::<CGFloat>(),
            value: NonNull::from(&height).cast(),
        };
        let settings = [
            setting(CTParagraphStyleSpecifier::MinimumLineHeight),
            setting(CTParagraphStyleSpecifier::MaximumLineHeight),
        ];
        // SAFETY: two settings of a `CGFloat` each, copied by the style, and
        // static keys.
        unsafe {
            let style = CTParagraphStyle::new(settings.as_ptr(), settings.len());
            let language = CFString::from_str(language.unwrap_or("en"));
            let attributes = CFDictionary::<CFString, CFType>::from_slices(
                &[
                    kCTFontAttributeName,
                    kCTParagraphStyleAttributeName,
                    kCTLanguageAttributeName,
                ],
                &[font.as_ref(), style.as_ref(), language.as_ref()],
            );
            let text = CFString::from_str(text);
            CFAttributedString::new(None, Some(&text), Some(attributes.as_opaque()))
        }
        .expect("an attributed string")
    }

    fn line(text: &str, font: &CTFont, language: Option<&str>) -> CFRetained<CTLine> {
        // SAFETY: a valid attributed string.
        unsafe { CTLine::with_attributed_string(&attributed(text, font, language, 0.0)) }
    }

    /// How far below the top of the text CoreText puts its third baseline.
    fn baseline(text: &str, font: &CTFont, language: Option<&str>, height: CGFloat) -> CGFloat {
        let all = CFRange {
            location: 0,
            length: 0,
        };
        let area = CGRect::new(
            CGPoint::ZERO,
            objc2_core_foundation::CGSize::new(1000.0, 1000.0),
        );
        // SAFETY: a valid string and path, and room for the one origin read.
        unsafe {
            let string = attributed(text, font, language, height);
            let path = CGPath::with_rect(area, std::ptr::null());
            let frame: CFRetained<CTFrame> =
                CTFramesetter::with_attributed_string(&string).frame(all, &path, None);
            let mut origin = CGPoint::ZERO;
            let third = CFRange {
                location: 2,
                length: 1,
            };
            frame.line_origins(third, NonNull::from(&mut origin));
            1000.0 - origin.y
        }
    }

    /// The bounds [`cjk_reach`] gives hold on the system that runs this, in
    /// every font its system font takes these characters from, whose baselines
    /// are the system font's own on every line. A new system font that breaks them fails
    /// here.
    #[test]
    fn the_system_fonts_cjk_keeps_its_bounds() {
        const RANGES: [(u32, u32); 5] = [
            (0x3001, 0x3002),
            (0x3041, 0x309E),
            (0x30A1, 0x30FE),
            (0x4E00, 0x9FFF),
            (0xFF01, 0xFF20),
        ];
        let languages = [
            None,
            Some("zh-Hans"),
            Some("zh-Hant"),
            Some("zh-HK"),
            Some("ja"),
        ];
        // Ultra light to bold, `HEAVIEST`.
        for weight in [-0.8, -0.6, -0.4, 0.0, 0.23, 0.3, 0.4] {
            for size in [11.0, 16.0, 32.0] {
                let font = system_font(size, weight);
                for language in languages {
                    let mut seen = Vec::new();
                    for (from, to) in RANGES {
                        let chars: Vec<char> = (from..=to).filter_map(char::from_u32).collect();
                        let line = line(&chars.iter().collect::<String>(), &font, language);
                        // SAFETY: the line's own runs and attributes, and
                        // buffers of each run's glyph count.
                        unsafe {
                            let runs = line.glyph_runs();
                            for i in 0..runs.count() {
                                let run = &*runs.value_at_index(i).cast::<CTRun>();
                                let count = run.glyph_count() as usize;
                                let mut glyphs = vec![0u16; count];
                                let mut at = vec![0 as CFIndex; count];
                                let mut boxes = vec![CGRect::ZERO; count];
                                let all = CFRange {
                                    location: 0,
                                    length: 0,
                                };
                                let glyph = NonNull::new_unchecked(glyphs.as_mut_ptr());
                                run.glyphs(all, glyph);
                                run.string_indices(all, NonNull::new_unchecked(at.as_mut_ptr()));
                                let attributes = run.attributes();
                                let attributes: &CFDictionary<CFString, CFType> =
                                    attributes.cast_unchecked();
                                let used = attributes
                                    .get(kCTFontAttributeName)
                                    .and_then(|f| f.downcast::<CTFont>().ok())
                                    .expect("a run's font");
                                used.bounding_rects_for_glyphs(
                                    CTFontOrientation::Horizontal,
                                    glyph,
                                    boxes.as_mut_ptr(),
                                    count as CFIndex,
                                );
                                let name = used.post_script_name().to_string();
                                for (b, &at) in boxes.iter().zip(&at) {
                                    let c = chars[at as usize];
                                    let most = f64::from(cjk_reach(c).expect("a known range"));
                                    assert!(
                                        b.size.height <= 0.0 || -b.origin.y <= most * size,
                                        "{c} of {name} at {size}, weight {weight}: {} of {most}",
                                        -b.origin.y / size
                                    );
                                }
                                if !seen.contains(&name) {
                                    seen.push(name);
                                    // The third line, where a gap shows.
                                    let c = chars[at[0] as usize];
                                    let c = format!("{c}\n{c}\n{c}");
                                    for height in [size * 0.8, size, size * 1.25] {
                                        let own = baseline("H\nH\nH", &font, language, height);
                                        let its = baseline(&c, &font, language, height);
                                        assert!(
                                            its <= own + 0.01,
                                            "{c} at {size}/{height}, weight {weight}: \
                                             {its} below {own}"
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// The glyphs' remembered descents give what the line's own outlines do,
    /// in every script and font, first measured or not.
    #[test]
    fn remembered_glyphs_reach_as_far_as_their_outlines() {
        let inks = InkDescents::default();
        for size in [11.0, 16.0, 31.5, 48.0] {
            for font in [
                system_font(size, 0.0),
                system_font(size, 0.4),
                system_font(size, 0.62),
                named_font("Georgia", size),
                named_font("Zapfino", size),
                named_font("Menlo-Italic", size),
            ] {
                for text in [
                    "1234 Total",
                    "Sign in gjpqy",
                    "設定，中文 Sign",
                    "한국어 ぱジ",
                    "😀🎉👨‍👩‍👧",
                    "مرحبا عيج",
                    "ญฐ ผู้",
                    "हिन्दी",
                    "Ģç é\u{323}ş q\u{323}",
                    "│┃",
                    "བསྒྲུབ",
                    " ",
                ] {
                    let line = line(text, &font, None);
                    for _ in 0..2 {
                        // At a scale no glyph is between pixels in.
                        match (inks.line(&line, 0.0, 1e4), path_ink(&line)) {
                            (Some(a), Some(b)) => {
                                assert!((a - b).abs() < 0.03, "{text} at {size}: {a}, {b}");
                            }
                            (a, b) => assert_eq!(a, b, "{text} at {size}"),
                        }
                    }
                }
            }
        }
    }

    /// Only a line that may pass the box is asked for its glyphs: no line of a
    /// text with room for its fonts, one of a tight text.
    #[test]
    fn only_lines_that_may_pass_the_box_are_read() {
        let inks = InkDescents::default();
        let font = system_font(16.0, 0.0);
        let text = line("gjpqy", &font, None);
        let read = |reach: CGFloat, baselines: &[CGFloat], height: CGFloat| {
            LINES_READ.with(|n| n.set(0));
            let lines = baselines.iter().map(|&y| (&*text, y));
            let over = ink_overhang(lines, reach, 16.0, height, 2.0, &inks);
            (LINES_READ.with(std::cell::Cell::get), over)
        };
        assert_eq!(read(3.4, &[36.0, 20.0, 4.0], 48.0), (0, 0.0));
        let (asked, over) = read(3.4, &[34.0, 18.0, 2.0], 48.0);
        assert_eq!(asked, 1);
        assert!(over > 0.5 && over < 1.8, "{over}");
        // A baseline between two pixels is drawn at the lower one.
        assert_eq!(read(3.4, &[3.75], 16.0).0, 0);
        assert_eq!(read(3.4, &[3.45], 16.0).0, 1);
        // A line of spaces draws nothing, wherever its baseline is.
        let blank = line(" ", &font, None);
        let over = ink_overhang([(&*blank, -2.0)], 3.4, 16.0, 16.0, 2.0, &inks);
        assert_eq!(over, 0.0);
        // A box too short for the line cuts it.
        assert_eq!(read(3.4, &[-10.0], 4.0), (0, 0.0));
    }

    /// Common text is within its fonts' descent; other scripts can pass it.
    #[test]
    fn glyphs_reach_their_fonts_descent_or_their_size() {
        for text in [
            "Sign in, 1,234",
            "Café",
            "国家，中文",
            "한국어",
            "ぱジ",
            "“…”",
        ] {
            assert_eq!(glyph_reach(text, 3.4, 16.0), 3.4, "{text}");
        }
        for text in ["👨‍👩‍👧🇨🇳", "Hi 😀"] {
            assert_eq!(glyph_reach(text, 3.4, 16.0), 4.0, "{text}");
        }
        for text in ["ç", "Ģ", "ผู้", "عيج", "│"] {
            assert_eq!(glyph_reach(text, 3.4, 16.0), 16.0, "{text}");
        }
    }

    /// Characters say before typesetting that they stay inside a tight line;
    /// a font or weight they are not known in, or features, leave it to the
    /// lines.
    #[test]
    fn characters_tell_which_texts_stay_inside() {
        let reach = |content: &str, size: f32, change: &dyn Fn(&mut ResolvedTextStyle)| {
            let mut style = ResolvedTextStyle {
                font_size: Points(size),
                line_height: Points(size),
                ..Default::default()
            };
            change(&mut style);
            let mut text = AttributedText::default();
            text.push(content, style);
            let font = system_font(CGFloat::from(size), 0.0);
            // SAFETY: a valid font.
            let (ascent, descent) = unsafe { (font.ascent(), font.descent()) };
            let height = CGFloat::from(size);
            let line = FixedLine {
                height,
                strut_ascent: ascent,
                baseline: (ascent + (height - ascent - descent) / 2.0).round(),
                scale: 2.0,
            };
            line.reach_past(&text, &InkDescents::default(), |_| font.clone())
        };
        let same = |_: &mut ResolvedTextStyle| {};
        for size in [16.0, 32.0] {
            for text in ["1234 Total", "设置中心", "Home 设置", "カナ。", " \n"] {
                assert_eq!(reach(text, size, &same), 0.0, "{text} at {size}");
            }
            for text in ["Sign in", "设置，", "ผู้", "عيج", "Ģ", "한국어"] {
                assert!(reach(text, size, &same) > 0.0, "{text} at {size}");
            }
            // A named font's own characters are known as well.
            let named = |s: &mut ResolvedTextStyle| {
                s.font_family = Some(nsh_core::FontFamily::new("Georgia"));
            };
            assert_eq!(reach("1234 Total", size, &named), 0.0);
            assert!(reach("Sign in", size, &named) > 0.0);
            assert!(reach("设置中心", size, &named) > 0.0);
            assert!(reach("设置中心", size, &|s| s.font_weight = 800) > 0.0);
            assert!(reach("1234 Total", size, &|s| s.baseline_shift = Points(-6.0)) > 0.0);
        }
    }
}
