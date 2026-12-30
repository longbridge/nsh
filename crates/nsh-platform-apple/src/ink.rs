//! How far the glyphs of a text reach below the box a fixed `lineHeight`
//! gives it, for the macOS and iOS text engines: a text that stays inside
//! needs no room below, and finding that out must cost it nothing.

use std::{
    ptr::NonNull,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU32, Ordering},
    },
};

use nsh_core::{AttributedText, ResolvedTextStyle};
use objc2_core_foundation::{
    CFDictionary, CFIndex, CFRange, CFRetained, CFString, CFType, CGFloat, CGPoint, CGRect,
};
use objc2_core_text::{
    CTFont, CTFontOrientation, CTFontSymbolicTraits, CTLine, CTLineBoundsOptions, CTRun,
    CTRunStatus, kCTFontAttributeName, kCTRunDelegateAttributeName,
};

use crate::generations::Generations;

/// The most glyphs of one font remembered in each of two generations. A new
/// ideograph takes some microseconds to measure, so a list scrolled back and forth
/// is to find those it showed.
const GLYPHS: usize = 2048;

/// A font, equal to every other one of its name, size, weight, axes and slant:
/// Core Text makes the fonts a line falls back to again for each line. Two that
/// differ only in their features are equal too: a feature picks other glyphs,
/// and what is kept is kept by glyph.
#[derive(PartialEq, Eq, Hash)]
struct Face(CFRetained<CTFont>);

// SAFETY: a `CTFont` is immutable, and CoreText allows any thread to use it.
unsafe impl Send for Face {}
// SAFETY: as above.
unsafe impl Sync for Face {}

impl Face {
    fn new(font: &CTFont) -> Self {
        // SAFETY: a live font.
        Face(unsafe { CFRetained::retain(NonNull::from(font)) })
    }

    /// Measures `glyphs` into `inks`, as many.
    fn measure(&self, glyphs: &[u16], inks: &mut [f32]) {
        let mut boxes = [CGRect::ZERO; 128];
        assert!(glyphs.len() <= boxes.len());
        let Some(first) = glyphs.first() else {
            return;
        };
        #[cfg(test)]
        GLYPHS_MEASURED.with(|n| n.set(n.get() + glyphs.len()));
        // SAFETY: `glyphs.len()` glyphs, and room for as many boxes.
        unsafe {
            self.0.bounding_rects_for_glyphs(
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
}

/// How far below the baseline each glyph of a font ends, measured once
/// (negative: above it; negative infinity: it draws nothing).
struct GlyphInk {
    face: Face,
    /// Its glyphs are pictures (emoji).
    pictures: bool,
    glyphs: Mutex<Generations<u16, f32, GLYPHS>>,
}

/// The same by ASCII character, for a font texts are styled with.
struct AsciiInk {
    face: Face,
    /// The bits of an `f32` (NaN: not measured, infinity: not in the font).
    /// Read without a lock by every thread that prepares texts; two that
    /// measure one character at once store the same.
    ascii: [AtomicU32; 128],
}

impl AsciiInk {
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
            self.face.0.glyphs_for_characters(
                NonNull::from(&mut chars).cast(),
                NonNull::from(&mut glyphs).cast(),
                n as CFIndex,
            );
        }
        self.face.measure(&glyphs[..n], &mut inks[..n]);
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
    /// By address: the engines keep their fonts, and an entry its own, so no
    /// other one takes it.
    ascii: Mutex<Generations<usize, Arc<AsciiInk>, 64>>,
    glyphs: Mutex<Generations<Face, Arc<GlyphInk>, 64>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl InkDescents {
    fn ascii(&self, font: &CTFont) -> Arc<AsciiInk> {
        lock(&self.ascii).get_or_insert_with(std::ptr::from_ref(font) as usize, || {
            Arc::new(AsciiInk {
                face: Face::new(font),
                ascii: [const { AtomicU32::new(f32::NAN.to_bits()) }; 128],
            })
        })
    }

    fn glyphs(&self, font: &CTFont) -> Arc<GlyphInk> {
        lock(&self.glyphs).get_or_insert_with(Face::new(font), || {
            // SAFETY: a valid font.
            let traits = unsafe { font.symbolic_traits() };
            Arc::new(GlyphInk {
                face: Face::new(font),
                pictures: traits.contains(CTFontSymbolicTraits::TraitColorGlyphs),
                glyphs: Mutex::default(),
            })
        })
    }

    /// Forgets every font.
    pub fn clear(&self) {
        lock(&self.ascii).clear();
        lock(&self.glyphs).clear();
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
                let font = self.glyphs(&font);
                // A picture drawn at another size blurs over its edge.
                let edge = if font.pictures { 1.0 / scale } else { 0.0 };
                let mut known = lock(&font.glyphs);
                for k in 0..count as usize {
                    let baseline = drawn((*positions.add(k)).y);
                    let glyph = *glyphs.add(k);
                    let ink = known.get_or_insert_with(glyph, || {
                        let mut ink = [0.0];
                        font.face.measure(&[glyph], &mut ink);
                        ink[0]
                    });
                    most = most.max(baseline + f64::from(ink) + edge);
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
    /// How many glyphs were measured on it.
    static GLYPHS_MEASURED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The heaviest `fontWeight` whose Chinese and Japanese fonts have
/// their baseline where the system font has its own. Heavier ones take
/// characters from fonts that CoreText places lower.
const HEAVIEST: u16 = 700;

/// The furthest the glyphs of `text` can reach below a baseline in the system
/// font and those it falls back to, which reach `descent` and are `size` at
/// most: `descent`, which holds the glyphs of Latin text, or `quarter` of their
/// size for Chinese, Japanese and Korean, whose glyphs end above it by a margin,
/// and a point more for an emoji, which the system draws larger in small text and
/// whose edge blurs. Other glyphs can pass it (Thai's lower vowels, `ģ`, a box
/// drawing line, the heaviest `_`, the pictures of `〽` and `㊗`), by less than the
/// font's size.
fn glyph_reach(text: &str, descent: CGFloat, quarter: CGFloat, size: CGFloat) -> CGFloat {
    let within = |c: char| {
        matches!(
            c,
            '\0'..='^'
                | '`'..='\u{B7}'
                | '\u{B9}'..='\u{C6}'
                | '\u{C8}'..='\u{E6}'
                | '\u{E8}'..='\u{FF}'
                | '\u{2010}'..='\u{2016}'
                | '\u{2018}'..='\u{2027}'
                | '\u{2E80}'..='\u{303C}'
                | '\u{303E}'..='\u{3296}'
                | '\u{329A}'..='\u{9FFF}'
                | '\u{AC00}'..='\u{D7A3}'
                | '\u{F900}'..='\u{FAFF}'
                | '\u{FF00}'..='\u{FF20}'
                | '\u{20000}'..='\u{3FFFF}'
        )
    };
    let is_emoji = |c: char| {
        matches!(
            c,
            '\u{200D}' | '\u{FE0F}' | '\u{1F1E6}'..='\u{1F1FF}' | '\u{1F300}'..='\u{1F9FF}'
        )
    };
    if text.is_ascii() && !text.contains('_') {
        descent
    } else if text.chars().all(within) {
        descent.max(quarter)
    } else if text.chars().all(|c| within(c) || is_emoji(c)) {
        descent.max(quarter + 1.0)
    } else {
        descent.max(size)
    }
}

/// The lines a fixed `lineHeight` gives a text.
pub struct FixedLine {
    pub height: CGFloat,
    /// The ascent and descent of the strut's font.
    pub strut: (CGFloat, CGFloat),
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

    /// How far the glyphs of `text` can reach below a baseline, if that may pass
    /// the bottom of a line (0: all stay inside). A line with room for its fonts
    /// asks nothing of its characters, ASCII ones tell how far they reach, and
    /// the rest is left to the typeset lines ([`ink_overhang`]): which font the
    /// system takes a character from, and how deep that one draws it, differs by
    /// its version and by the text around it.
    pub fn reach_past(
        &self,
        text: &AttributedText,
        inks: &InkDescents,
        font: impl Fn(&ResolvedTextStyle) -> CFRetained<CTFont>,
    ) -> CGFloat {
        // Where CoreText places a line of a font. The strut's is then moved to a
        // device pixel, and every line as much.
        let placed = |(up, below): (CGFloat, CGFloat)| {
            (up + ((self.height - up - below) / 2.0).max(0.0)).round()
        };
        let moved = (self.baseline - placed(self.strut)).max(0.0);
        let (mut baseline, mut down) = (self.baseline, 0.0 as CGFloat);
        // The most any font's size reaches, and a quarter of it.
        let (mut size, mut quarter) = (0.0 as CGFloat, 0.0 as CGFloat);
        let mut heavy = false;
        let mut raised_between = false;
        let (mut named, mut last) = (false, None);
        for span in &text.spans {
            let font = last.insert(font(&span.style));
            let shift = span.style.baseline_shift.0 as CGFloat;
            raised_between |= self.between_pixels(shift);
            named |= span.style.font_family.is_some();
            // SAFETY: a valid font.
            let (ascent, descent) = unsafe { (font.ascent(), font.descent()) };
            let (up, below) = (ascent + shift, descent - shift);
            // CoreText places a line by its own fonts: one with a taller or
            // shallower font alone has its baseline lower than the strut's.
            if (up, below) != self.strut {
                baseline = baseline.max(placed((up, below)) + moved);
            }
            down = down.max(below);
            let own = CGFloat::from(span.style.font_size.0);
            size = size.max(own - shift);
            quarter = quarter.max(own / 4.0 - shift);
            heavy |= span.style.font_weight > HEAVIEST;
        }
        let ascii = text.text.is_ascii();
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
                glyph_reach(&text.text, down, quarter, size)
            };
        // The fonts heavy characters fall back to can lower a baseline however
        // tall the line is: only the typeset lines tell.
        if heavy && !ascii {
            return reach;
        }
        if stays(reach) {
            return 0.0;
        }
        // The fonts have no room, but most texts have no glyph that needs it.
        let known = ascii.then(|| match (&text.spans[..], last) {
            ([_], Some(own)) => ascii_reach(text, inks, |_| own.clone()),
            _ => ascii_reach(text, inks, font),
        });
        match known.flatten().map(|known| known + slack) {
            Some(known) if stays(known) => 0.0,
            // Never 0, which says that no line needs a look.
            Some(known) => known.max(CGFloat::MIN_POSITIVE),
            None => reach,
        }
    }
}

/// How far the characters of an ASCII `text` reach below a baseline, if its fonts
/// have them all and it picks no other glyphs for them by feature.
fn ascii_reach(
    text: &AttributedText,
    inks: &InkDescents,
    font: impl Fn(&ResolvedTextStyle) -> CFRetained<CTFont>,
) -> Option<CGFloat> {
    let mut most: CGFloat = 0.0;
    // Spans follow each other, in UTF-16 units: bytes, of ASCII.
    let mut start = 0;
    for span in &text.spans {
        let style = &span.style;
        if style.font_variant != Default::default()
            || style.font_feature_settings != Default::default()
        {
            return None;
        }
        let end = (span.end as usize).min(text.text.len());
        let part = text.text.get(start..end)?;
        start = end;
        let font = inks.ascii(&font(style));
        let mut deepest = part
            .bytes()
            .map(|c| font.ascii(c, part))
            .fold(f32::NEG_INFINITY, f32::max);
        // An ellipsis may take the place of any of it: as deep as a stop.
        deepest = deepest.max(font.ascii(b'.', "."));
        if deepest == f32::INFINITY {
            return None;
        }
        // Nothing drawn reaches nothing.
        if deepest.is_finite() {
            most = most.max(CGFloat::from(deepest - style.baseline_shift.0));
        }
    }
    (start == text.text.len()).then_some(most)
}

/// How far glyphs reach below the bottom of a box `height` tall (0: none
/// does), whose `lines` of a fixed `line_height` come top down, each with how
/// far its baseline is above that bottom. A line's glyphs are looked at only
/// where `reach` ([`FixedLine::reach_past`]) passes the bottom. Lines past a box too
/// short for them are not counted: it cuts them. `scale` is the screen's device
/// pixels per point.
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

    /// What [`FixedLine::reach_past`] takes for granted of the running system, up to
    /// [`HEAVIEST`]: a font that the system font takes Chinese and Japanese characters
    /// from ends them a quarter of its size below the baseline at most, and has
    /// that baseline where the system font has its own, on every line. A new
    /// system font that breaks it fails here.
    #[test]
    fn the_system_fonts_cjk_stays_near_its_baseline() {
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
            for size in [11.0, 32.0] {
                let font = system_font(size, weight);
                for language in languages {
                    let mut seen = Vec::new();
                    for (from, to) in RANGES {
                        let chars: Vec<char> = (from..=to).filter_map(char::from_u32).collect();
                        let line = line(&chars.iter().collect::<String>(), &font, language);
                        let mut drawn = 0;
                        // SAFETY: the line's own runs and attributes, and
                        // buffers of each run's glyph count.
                        unsafe {
                            let runs = line.glyph_runs();
                            for i in 0..runs.count() {
                                let run = &*runs.value_at_index(i).cast::<CTRun>();
                                let count = run.glyph_count() as usize;
                                let mut glyphs = vec![0u16; count];
                                let mut at = vec![0 as CFIndex; count];
                                let all = CFRange {
                                    location: 0,
                                    length: 0,
                                };
                                run.glyphs(all, NonNull::new_unchecked(glyphs.as_mut_ptr()));
                                run.string_indices(all, NonNull::new_unchecked(at.as_mut_ptr()));
                                let attributes = run.attributes();
                                let attributes: &CFDictionary<CFString, CFType> =
                                    attributes.cast_unchecked();
                                let used = attributes
                                    .get(kCTFontAttributeName)
                                    .and_then(|f| f.downcast::<CTFont>().ok())
                                    .expect("a run's font");
                                let name = used.post_script_name().to_string();
                                // Boxes for characters no font has.
                                if name != "LastResort" {
                                    drawn += count;
                                }
                                for (glyphs, at) in glyphs.chunks(128).zip(at.chunks(128)) {
                                    let mut inks = [0.0; 128];
                                    Face::new(&used).measure(glyphs, &mut inks[..glyphs.len()]);
                                    for (&ink, &at) in inks.iter().zip(at) {
                                        assert!(
                                            f64::from(ink) <= size / 4.0,
                                            "{} of {name} at {size}, weight {weight}: {ink}",
                                            chars[at as usize],
                                        );
                                    }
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
                        assert!(
                            drawn * 2 > chars.len(),
                            "{from:X} at {size}, weight {weight}: {drawn} characters with a font"
                        );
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

    /// The glyphs of a font a line falls back to are measured once, though the
    /// next line has that font as another object.
    #[test]
    fn fallback_fonts_glyphs_are_measured_once() {
        let font = system_font(16.0, 0.0);
        let inks = InkDescents::default();
        for text in ["설정 중앙", "مرحبا عيج", "ผู้ใหญ่", "国家，"] {
            GLYPHS_MEASURED.with(std::cell::Cell::take);
            let first = inks.line(&line(text, &font, None), 0.0, 2.0);
            assert!(GLYPHS_MEASURED.with(std::cell::Cell::take) > 0, "{text}");
            let again = inks.line(&line(text, &font, None), 0.0, 2.0);
            assert_eq!(GLYPHS_MEASURED.with(std::cell::Cell::take), 0, "{text}");
            assert_eq!(first, again, "{text}");
        }
    }

    /// Fonts that differ only in their size, or only in their optical size, keep
    /// depths of their own, whichever comes first.
    #[test]
    fn sizes_and_axes_keep_their_own_depths() {
        let font = |size: CGFloat, optical: CGFloat| {
            let font = system_font(size, 0.0);
            // SAFETY: a valid font, and a numeric axis with its value.
            unsafe {
                let axis = CFNumber::new_i32(i32::from_be_bytes(*b"opsz"));
                let descriptor = font.font_descriptor().copy_with_variation(&axis, optical);
                font.copy_with_attributes(0.0, std::ptr::null(), Some(&descriptor))
            }
        };
        let depth = |inks: &InkDescents, font: &CTFont| {
            inks.line(&line("gjpqy", font, None), 0.0, 2.0)
                .expect("ink")
        };
        let fonts = [font(16.0, 17.0), font(16.0, 28.0), font(17.0, 17.0)];
        let own = [0, 1, 2].map(|i| depth(&InkDescents::default(), &fonts[i]));
        assert!(own[0] != own[2], "{own:?}");
        // Older systems give the system font the optical size of its size whatever is
        // asked for: the first two are one font there.
        assert_eq!(own[0] == own[1], fonts[0] == fonts[1], "{own:?}");
        for order in [[0, 1, 2], [2, 1, 0]] {
            let inks = InkDescents::default();
            for i in order {
                assert_eq!(depth(&inks, &fonts[i]), own[i], "{i} of {order:?}");
            }
        }
    }

    /// Common text is within its fonts' descent; other scripts can pass it.
    #[test]
    fn glyphs_reach_their_fonts_descent_or_their_size() {
        assert_eq!(glyph_reach("Sign in, 1,234", 3.4, 4.0, 16.0), 3.4);
        for text in ["Café", "国家，中文", "한국어", "ぱジ", "“…”"] {
            assert_eq!(glyph_reach(text, 3.4, 4.0, 16.0), 4.0, "{text}");
        }
        for text in ["👨‍👩‍👧🇨🇳", "Hi 😀"] {
            assert_eq!(glyph_reach(text, 3.4, 4.0, 16.0), 5.0, "{text}");
        }
        for text in ["ç", "Ģ", "ผู้", "عيج", "│", "a_b", "〽", "㊗"] {
            assert_eq!(glyph_reach(text, 3.4, 4.0, 16.0), 16.0, "{text}");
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
            let own = CGFloat::from(size);
            let flat = Some(nsh_core::FontFamily::new("Helvetica Neue"));
            let font = if text.spans[0].style.font_family == flat {
                named_font("Helvetica Neue", own)
            } else {
                system_font(own, 0.0)
            };
            // SAFETY: a valid font.
            let (ascent, descent) = unsafe { (font.ascent(), font.descent()) };
            let height = CGFloat::from(text.spans[0].style.line_height.0);
            let line = FixedLine {
                height,
                strut: (ascent, descent),
                baseline: (ascent + (height - ascent - descent) / 2.0).round(),
                scale: 2.0,
            };
            line.reach_past(&text, &InkDescents::default(), |_| font.clone())
        };
        let same = |_: &mut ResolvedTextStyle| {};
        for size in [16.0, 32.0] {
            for text in ["1234 Total", " \n"] {
                assert_eq!(reach(text, size, &same), 0.0, "{text} at {size}");
            }
            for text in ["Sign in", "设置中心", "ผู้", "عيج", "Ģ", "한국어"] {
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
            // A lowered ellipsis can take the place of blank lines.
            assert!(reach(" \n", size, &|s| s.baseline_shift = Points(-6.0)) > 0.0);
            // Letters that end on a baseline past the box still need a look, in a
            // font whose stops and letters go no deeper than that.
            let past = |s: &mut ResolvedTextStyle| {
                s.font_family = Some(nsh_core::FontFamily::new("Helvetica Neue"));
                s.line_height = Points(size * 0.25);
            };
            assert!(reach("HI", size, &past) > 0.0);
            assert!(reach("1234 Total", size, &|s| s.baseline_shift = Points(-6.0)) > 0.0);
        }
    }
}
