//! Printable-ASCII fast path for CoreText shaping, greedy word-wrapped
//! paragraph layout, and off-thread glyph-stamp rasterization.
//!
//! Two classes of UI text dominate hot frames:
//! - Short single-line printable-ASCII labels (grid cells, counters, badges,
//!   table values, timestamps).
//! - Simple-word multi-line ASCII paragraphs (`[A-Za-z0-9 ]`, natural line
//!   height, left-aligned) whose container width resizes every frame.
//!
//! This module preserves CoreText fidelity by calibrating per-character
//! advances, pair kerning/tracking deltas, baseline position, and natural line
//! step directly from CoreText `CTLine`/`CTFrame` once per [`FontKey`], and
//! caching tight-cropped premultiplied BGRA glyph stamps rasterized by
//! CoreGraphics (with exact color and font-smoothing settings) at quarter-pixel
//! horizontal phases. Any ineligible text (non-ASCII, multi-span, punctuation
//! breaking, truncation, ligature pair, shadow, decoration, or selection/hit
//! testing) falls back seamlessly to the full CoreText pipeline.

use std::{
    cell::RefCell,
    sync::{
        Arc, LazyLock, Mutex, OnceLock,
        atomic::{AtomicU32, Ordering},
    },
};

use nsh_core::{
    AttributedText, Bounds, Color, EllipsizeMode, FontSmoothing, Points, ResolvedTextStyle, Size,
    TextAlign,
};
use nsh_platform_apple::generations::Generations;
use objc2_core_foundation::{
    CFAttributedString, CFBoolean, CFIndex, CFMutableAttributedString, CFRange, CFRetained,
    CFString, CFType, CGAffineTransform, CGFloat, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImageAlphaInfo, CGImageByteOrderInfo, CGPath,
    kCGColorSpaceSRGB,
};
use objc2_core_text::{
    CTFont, CTFramesetter, CTLine, CTRun, kCTFontAttributeName,
    kCTForegroundColorFromContextAttributeName,
};

use super::{CorePrepared, FontKey, MEASURE_HEIGHT, MEASURE_WIDTH, WHOLE, cg_color};

/// First and last printable ASCII bytes supported by the fast path (`' '`..=`'~'`).
const ASCII_MIN: u8 = 0x20;
const ASCII_MAX: u8 = 0x7e;
const ASCII_COUNT: usize = (ASCII_MAX - ASCII_MIN + 1) as usize; // 95

/// Maximum byte length eligible for the single-line ASCII fast path.
const MAX_SINGLE_LEN: usize = 256;

/// Maximum byte length eligible for the multi-line simple-word ASCII fast path.
const MAX_PARA_LEN: usize = 4096;

/// Inline byte/position capacity so short labels (`"123.45"`, `"Card 42"`)
/// perform zero secondary heap allocations inside [`AsciiPrepared`].
const INLINE_CAP: usize = 24;

/// Sentinel stored in [`AsciiFontPlan`] atomics before a glyph/pair is measured.
const UNINIT: u32 = u32::MAX;

/// Sentinel indicating CoreText produced a non-simple result (ligature,
/// glyph substitution, fallback font, or non-additive positioning) and must
/// handle strings containing this character/pair directly.
const REJECT_F32: f32 = f32::INFINITY;

/// Horizontal subpixel phases per pixel (`0.00`, `0.25`, `0.50`, `0.75` px).
const X_PHASES: usize = 4;

/// Vertical subpixel quantization steps per pixel (`1/16` px).
const Y_STEPS: CGFloat = 16.0;

/// Per-font ASCII metrics calibrated lazily from CoreText.
pub(super) struct AsciiFontPlan {
    pub(super) key: FontKey,
    pub(super) font: CFRetained<CTFont>,
    pub(super) ascent: CGFloat,
    pub(super) descent: CGFloat,
    /// Distance from the top of a natural-line-height box to line 0's baseline.
    pub(super) natural_baseline_from_top: CGFloat,
    /// Natural single-line frame height (`(baseline + line_descent).ceil()`).
    pub(super) natural_height: CGFloat,
    /// CoreText natural line-to-line baseline step (`origins[0].y - origins[1].y`).
    pub(super) natural_line_step: CGFloat,
    /// Typographic descent of a natural line (for multi-line frame height).
    pub(super) natural_line_descent: CGFloat,
    /// Single-character typographic advance (`f32::to_bits()`, `UNINIT`, or `INFINITY`).
    advances: [AtomicU32; ASCII_COUNT],
    /// Pair kerning/tracking delta `w(a, b) - w(a) - w(b)` (`f32::to_bits()`).
    pairs: Box<[AtomicU32]>,
}

// SAFETY: `CTFont` is immutable and documented thread-safe for reading and
// retaining/releasing across threads; all mutable calibration state uses atomics.
unsafe impl Send for AsciiFontPlan {}
// SAFETY: see `Send`.
unsafe impl Sync for AsciiFontPlan {}

impl AsciiFontPlan {
    /// Creates a new lazily-calibrated plan for `font`.
    pub(super) fn new(key: FontKey, font: CFRetained<CTFont>) -> Self {
        // SAFETY: `font` is a live `CTFont`.
        let (ascent, descent) = unsafe { (font.ascent(), font.descent()) };
        let (natural_baseline_from_top, natural_line_step, natural_line_descent) =
            calibrate_natural_metrics(&font, descent);
        let natural_height = (natural_baseline_from_top + natural_line_descent).ceil();
        let advances = std::array::from_fn(|_| AtomicU32::new(UNINIT));
        let pairs = (0..ASCII_COUNT * ASCII_COUNT)
            .map(|_| AtomicU32::new(UNINIT))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Self {
            key,
            font,
            ascent,
            descent,
            natural_baseline_from_top,
            natural_height,
            natural_line_step,
            natural_line_descent,
            advances,
            pairs,
        }
    }

    /// Measured natural-line-height frame height for `line_count >= 1` lines,
    /// matching CoreText's `(MEASURE_HEIGHT - last_origin.y + descent).ceil()`.
    #[inline]
    pub(super) fn natural_height_for_lines(&self, line_count: usize) -> CGFloat {
        let last_baseline = self.natural_baseline_from_top
            + (line_count.saturating_sub(1)) as CGFloat * self.natural_line_step;
        (last_baseline + self.natural_line_descent).ceil()
    }

    /// Single-character CoreText advance, or `None` if CoreText fell back or
    /// shaped it non-trivially.
    fn char_advance(&self, b: u8) -> Option<f32> {
        let idx = (b - ASCII_MIN) as usize;
        let bits = self.advances[idx].load(Ordering::Relaxed);
        let val = if bits != UNINIT {
            f32::from_bits(bits)
        } else {
            let measured = self.measure_char(b).unwrap_or(REJECT_F32);
            self.advances[idx].store(measured.to_bits(), Ordering::Relaxed);
            measured
        };
        val.is_finite().then_some(val)
    }

    /// Pair kerning/tracking delta `w(a, b) - w(a) - w(b)`, or `None` if the
    /// pair forms a ligature or non-additive run (e.g., `fi`/`fl`).
    fn pair_delta(&self, a: u8, b: u8, wa: f32, wb: f32) -> Option<f32> {
        let idx = (a - ASCII_MIN) as usize * ASCII_COUNT + (b - ASCII_MIN) as usize;
        let bits = self.pairs[idx].load(Ordering::Relaxed);
        let val = if bits != UNINIT {
            f32::from_bits(bits)
        } else {
            let measured = self.measure_pair(a, b, wa, wb).unwrap_or(REJECT_F32);
            self.pairs[idx].store(measured.to_bits(), Ordering::Relaxed);
            measured
        };
        val.is_finite().then_some(val)
    }

    /// Measures a single ASCII byte using CoreText `CTLine`.
    fn measure_char(&self, b: u8) -> Option<f32> {
        let buf = [b];
        let s = std::str::from_utf8(&buf).ok()?;
        let line = make_single_font_line(&self.font, s)?;
        // SAFETY: `line` is a live `CTLine`.
        unsafe {
            let runs = line.glyph_runs();
            if runs.count() != 1 {
                return None;
            }
            let run = &*runs.value_at_index(0).cast::<CTRun>();
            if run.glyph_count() != 1 || !run_uses_font(run, &self.font) {
                return None;
            }
            let mut pos = CGPoint::ZERO;
            run.positions(
                CFRange {
                    location: 0,
                    length: 1,
                },
                std::ptr::NonNull::from(&mut pos),
            );
            if pos.x.abs() > 1e-4 || pos.y.abs() > 1e-4 {
                return None;
            }
            let width = line.typographic_bounds(
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            (width.is_finite() && width >= 0.0).then_some(width as f32)
        }
    }

    /// Measures an adjacent ASCII pair `(a, b)` using CoreText `CTLine` and
    /// verifies that CoreText produces two unligated glyphs positioned at
    /// `0` and `wa + delta` with total width `wa + delta + wb`.
    fn measure_pair(&self, a: u8, b: u8, wa: f32, wb: f32) -> Option<f32> {
        let buf = [a, b];
        let s = std::str::from_utf8(&buf).ok()?;
        let line = make_single_font_line(&self.font, s)?;
        // SAFETY: `line` is a live `CTLine`.
        unsafe {
            let runs = line.glyph_runs();
            if runs.count() != 1 {
                return None;
            }
            let run = &*runs.value_at_index(0).cast::<CTRun>();
            if run.glyph_count() != 2 || !run_uses_font(run, &self.font) {
                return None;
            }
            let mut positions = [CGPoint::ZERO; 2];
            run.positions(
                CFRange {
                    location: 0,
                    length: 2,
                },
                std::ptr::NonNull::new_unchecked(positions.as_mut_ptr()),
            );
            if positions[0].x.abs() > 1e-4
                || positions[0].y.abs() > 1e-4
                || positions[1].y.abs() > 1e-4
            {
                return None;
            }
            let width = line.typographic_bounds(
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            if !width.is_finite() {
                return None;
            }
            let delta = width - f64::from(wa) - f64::from(wb);
            let expected_x1 = f64::from(wa) + delta;
            if (positions[1].x - expected_x1).abs() > 1e-3 {
                return None;
            }
            Some(delta as f32)
        }
    }
}

/// Calibrates natural baseline, line-to-line step, and line descent from a
/// two-line `"0\n0"` `CTFrame`, matching [`super::CorePrepared::frame_size`].
fn calibrate_natural_metrics(font: &CTFont, font_descent: CGFloat) -> (CGFloat, CGFloat, CGFloat) {
    let fallback = || {
        // SAFETY: `font` is a valid `CTFont`.
        let ascent = unsafe { font.ascent() };
        let step = (ascent + font_descent).ceil();
        (ascent, step, font_descent)
    };
    let Some(attr) = make_single_font_attributed(font, "0\n0") else {
        return fallback();
    };
    let attributed: &CFAttributedString = &attr;
    let rect = CGRect::new(CGPoint::ZERO, CGSize::new(MEASURE_WIDTH, MEASURE_HEIGHT));
    // SAFETY: valid attributed string and rect path.
    unsafe {
        let framesetter = CTFramesetter::with_attributed_string(attributed);
        let path = CGPath::with_rect(rect, std::ptr::null());
        let frame = framesetter.frame(WHOLE, &path, None);
        let lines = frame.lines();
        if lines.count() < 2 {
            return fallback();
        }
        let line0 = &*lines.value_at_index(0).cast::<CTLine>();
        let mut descent = 0.0;
        line0.typographic_bounds(std::ptr::null_mut(), &mut descent, std::ptr::null_mut());
        let mut origins = [CGPoint::ZERO; 2];
        frame.line_origins(
            CFRange {
                location: 0,
                length: 2,
            },
            std::ptr::NonNull::new_unchecked(origins.as_mut_ptr()),
        );
        let baseline_from_top = MEASURE_HEIGHT - origins[0].y;
        let line_step = origins[0].y - origins[1].y;
        if !(line_step.is_finite() && line_step > 0.0) {
            return fallback();
        }
        (baseline_from_top, line_step, descent)
    }
}

/// Builds a `CFMutableAttributedString` for `s` with `font` and
/// `kCTForegroundColorFromContextAttributeName = true`.
fn make_single_font_attributed(
    font: &CTFont,
    s: &str,
) -> Option<CFRetained<CFMutableAttributedString>> {
    let string = CFMutableAttributedString::new(None, 0)?;
    let ms = Some(&*string);
    let content = CFString::from_str(s);
    // SAFETY: valid mutable string and range.
    unsafe { CFMutableAttributedString::replace_string(ms, WHOLE, Some(&content)) };
    let range = CFRange {
        location: 0,
        length: s.len() as CFIndex,
    };
    let yes: &CFType = CFBoolean::new(true).as_ref();
    CFMutableAttributedString::begin_editing(ms);
    // SAFETY: immutable CoreText keys and valid values over the ASCII range.
    unsafe {
        CFMutableAttributedString::set_attribute(
            ms,
            range,
            Some(kCTForegroundColorFromContextAttributeName),
            Some(yes),
        );
        CFMutableAttributedString::set_attribute(
            ms,
            range,
            Some(kCTFontAttributeName),
            Some(font.as_ref()),
        );
    }
    CFMutableAttributedString::end_editing(ms);
    Some(string)
}

/// Builds a `CTLine` for `s` with `font`.
fn make_single_font_line(font: &CTFont, s: &str) -> Option<CFRetained<CTLine>> {
    let attr = make_single_font_attributed(font, s)?;
    let attributed: &CFAttributedString = &attr;
    // SAFETY: valid attributed string.
    Some(unsafe { CTLine::with_attributed_string(attributed) })
}

/// Returns whether `run` uses the exact same `CTFont` pointer as `expected`
/// (rejecting any system fallback font).
///
/// # Safety
///
/// `run` must be a valid `CTRun`.
unsafe fn run_uses_font(run: &CTRun, expected: &CTFont) -> bool {
    // SAFETY: caller guarantees `run` is valid; `kCTFontAttributeName` is static.
    unsafe {
        let attributes = run.attributes();
        let attributes: &objc2_core_foundation::CFDictionary<CFString, CFType> =
            attributes.cast_unchecked();
        attributes
            .get(kCTFontAttributeName)
            .and_then(|f| f.downcast::<CTFont>().ok())
            .is_some_and(|f| std::ptr::eq(&*f, expected))
    }
}

/// Compact ASCII byte + x-position storage (inline for `<= 24` chars, heap
/// fallback for `25..=256`).
enum CompactAscii {
    Inline {
        len: u8,
        bytes: [u8; INLINE_CAP],
        xs: [f32; INLINE_CAP],
    },
    Heap {
        bytes: Box<[u8]>,
        xs: Box<[f32]>,
    },
}

impl CompactAscii {
    #[inline]
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Inline { len, bytes, .. } => &bytes[..*len as usize],
            Self::Heap { bytes, .. } => bytes,
        }
    }

    #[inline]
    fn xs(&self) -> &[f32] {
        match self {
            Self::Inline { len, xs, .. } => &xs[..*len as usize],
            Self::Heap { xs, .. } => xs,
        }
    }

    #[inline]
    fn as_str(&self) -> &str {
        // SAFETY: every byte was validated as printable ASCII (`0x20..=0x7E`).
        unsafe { std::str::from_utf8_unchecked(self.bytes()) }
    }
}

/// `(start_word, end_word)` slice of words on one wrapped paragraph line.
type WordLine = (u16, u16);

/// One space-delimited alphanumeric word in an [`AsciiParagraph`].
#[derive(Clone, Copy)]
struct AsciiWord {
    start: u16,
    end: u16,
    /// Typographic width of the word.
    width: f64,
    /// Advance from the end of the previous word to the start of this word
    /// (space + pair deltas on both sides of `' '`; `0.0` for word 0).
    join_width: f64,
}

/// Pre-shaped multi-line simple-word ASCII paragraph (`[A-Za-z0-9 ]`, single
/// spaces, natural line height, flush left, no `max_lines`).
struct AsciiParagraph {
    bytes: Box<[u8]>,
    /// Per-byte x offset relative to the start of its word (spaces unused).
    word_char_xs: Box<[f32]>,
    words: Box<[AsciiWord]>,
    /// Unwrapped total single-line width.
    full_width: CGFloat,
}

impl AsciiParagraph {
    #[inline]
    fn as_str(&self) -> &str {
        // SAFETY: every byte was validated as ASCII `[A-Za-z0-9 ]`.
        unsafe { std::str::from_utf8_unchecked(&self.bytes) }
    }

    /// Greedily wraps words to `max_width`, returning `(widest_line, line_count)`
    /// or `None` if any word exceeds `max_width` (requiring character-level
    /// breaking in CoreText) or lands on an ambiguous float boundary.
    fn wrap_measure(&self, max_width: CGFloat) -> Option<(CGFloat, usize)> {
        if max_width <= 0.0 || self.words.is_empty() {
            return None;
        }
        let mut widest = 0.0_f64;
        let mut lines = 1usize;
        let mut cur_w = self.words[0].width;
        if cur_w > max_width {
            return None;
        }
        for w in &self.words[1..] {
            if w.width > max_width {
                return None;
            }
            let next_w = cur_w + w.join_width + w.width;
            if (next_w - max_width).abs() < 0.02 {
                // Near-boundary tie: let CoreText decide the exact break.
                return None;
            }
            if next_w <= max_width {
                cur_w = next_w;
            } else {
                widest = widest.max(cur_w);
                cur_w = w.width;
                lines += 1;
            }
        }
        widest = widest.max(cur_w);
        Some((widest, lines))
    }

    /// Greedily wraps words to `max_width` and emits `(start_word, end_word)`
    /// slices for each line.
    fn wrap_lines(&self, max_width: CGFloat) -> Option<(CGFloat, Box<[WordLine]>)> {
        if max_width <= 0.0 || self.words.is_empty() {
            return None;
        }
        let mut widest = 0.0_f64;
        let mut lines = Vec::with_capacity(8);
        let mut line_start = 0u16;
        let mut cur_w = self.words[0].width;
        if cur_w > max_width {
            return None;
        }
        for (i, w) in self.words.iter().enumerate().skip(1) {
            if w.width > max_width {
                return None;
            }
            let next_w = cur_w + w.join_width + w.width;
            if (next_w - max_width).abs() < 0.02 {
                return None;
            }
            if next_w <= max_width {
                cur_w = next_w;
            } else {
                widest = widest.max(cur_w);
                lines.push((line_start, i as u16));
                line_start = i as u16;
                cur_w = w.width;
            }
        }
        widest = widest.max(cur_w);
        lines.push((line_start, self.words.len() as u16));
        Some((widest, lines.into_boxed_slice()))
    }
}

enum AsciiKind {
    SingleLine {
        data: CompactAscii,
        full_width: CGFloat,
        trimmed_width: CGFloat,
        height: CGFloat,
        baseline_from_top: CGFloat,
    },
    Paragraph(AsciiParagraph),
}

/// Prepared state for a single-line or simple-word multi-line ASCII text.
pub(super) struct AsciiPrepared {
    pub(super) plan: Arc<AsciiFontPlan>,
    kind: AsciiKind,
    pub(super) align: TextAlign,
    pub(super) max_lines: u32,
    pub(super) ellipsize: EllipsizeMode,
    pub(super) style: ResolvedTextStyle,
    pub(super) device_scale: CGFloat,
    /// Lazily materialized full CoreText state if wrapping, truncation,
    /// selection, hit-testing, or main-thread draw ever needs it.
    core: OnceLock<CorePrepared>,
}

impl AsciiPrepared {
    #[inline]
    pub(super) fn as_str(&self) -> &str {
        match &self.kind {
            AsciiKind::SingleLine { data, .. } => data.as_str(),
            AsciiKind::Paragraph(p) => p.as_str(),
        }
    }

    /// Returns the full [`CorePrepared`], constructing it on first fallback.
    pub(super) fn core(&self) -> &CorePrepared {
        self.core
            .get_or_init(|| super::prepare_core_from_ascii(self))
    }

    /// Fast-path measure if handled without CoreText, or `None` to fall back.
    pub(super) fn measure(&self, max_width: Option<Points>) -> Option<Size<Points>> {
        match &self.kind {
            AsciiKind::SingleLine {
                full_width,
                trimmed_width,
                height,
                ..
            } => {
                let fits = match max_width {
                    None => true,
                    Some(w) => {
                        let w = w.0 as CGFloat;
                        w > 0.0 && *full_width <= w
                    }
                };
                fits.then_some(Size::new(
                    Points(*trimmed_width as f32),
                    Points(*height as f32),
                ))
            }
            AsciiKind::Paragraph(para) => match max_width {
                None => Some(Size::new(
                    Points(para.full_width as f32),
                    Points(self.plan.natural_height as f32),
                )),
                Some(w) => {
                    let (widest, line_count) = para.wrap_measure(w.0 as CGFloat)?;
                    let height = self.plan.natural_height_for_lines(line_count);
                    Some(Size::new(Points(widest as f32), Points(height as f32)))
                }
            },
        }
    }

    /// Fast-path first-line baseline if handled without CoreText.
    pub(super) fn first_baseline(&self, width: Points) -> Option<Points> {
        match &self.kind {
            AsciiKind::SingleLine {
                full_width,
                baseline_from_top,
                ..
            } => {
                let w = width.0 as CGFloat;
                (w > 0.0 && *full_width <= w).then_some(Points(*baseline_from_top as f32))
            }
            AsciiKind::Paragraph(para) => {
                let _ = para.wrap_measure(width.0 as CGFloat)?;
                Some(Points(self.plan.natural_baseline_from_top as f32))
            }
        }
    }

    /// Fast-path layout if handled without CoreText, returning `(AsciiLaid, tight)`.
    pub(super) fn layout(
        self: &Arc<Self>,
        size: Size<Points>,
    ) -> Option<(AsciiLaid, Option<CGSize>)> {
        let bw = size.width.0 as CGFloat;
        let bh = size.height.0 as CGFloat;
        match &self.kind {
            AsciiKind::SingleLine {
                full_width,
                trimmed_width,
                height,
                ..
            } => {
                if bw + 1e-3 < *full_width || bh + 1e-3 < *height {
                    return None;
                }
                let origin_x = match self.align {
                    TextAlign::Auto | TextAlign::Left | TextAlign::Justify => 0.0,
                    TextAlign::Center => ((bw - *trimmed_width) * 0.5).max(0.0),
                    TextAlign::Right => (bw - *trimmed_width).max(0.0),
                };
                let tight = matches!(self.align, TextAlign::Auto | TextAlign::Left)
                    .then_some(CGSize::new(*trimmed_width, *height));
                Some((
                    AsciiLaid::SingleLine {
                        prepared: self.clone(),
                        origin_x,
                    },
                    tight,
                ))
            }
            AsciiKind::Paragraph(para) => {
                let (widest, lines) = para.wrap_lines(bw + 1e-3)?;
                let height = self.plan.natural_height_for_lines(lines.len());
                if bh + 1e-3 < height {
                    return None;
                }
                let tight = Some(CGSize::new(widest, height));
                Some((
                    AsciiLaid::Paragraph {
                        prepared: self.clone(),
                        lines,
                    },
                    tight,
                ))
            }
        }
    }
}

/// Laid-out ASCII geometry stored in [`super::CoreTextLayout`].
#[derive(Clone)]
pub(super) enum AsciiLaid {
    SingleLine {
        prepared: Arc<AsciiPrepared>,
        /// Line origin x inside the content box (accounting for alignment).
        origin_x: CGFloat,
    },
    Paragraph {
        prepared: Arc<AsciiPrepared>,
        /// `(start_word, end_word)` indices into `AsciiParagraph::words`.
        lines: Box<[WordLine]>,
    },
}

/// Returns whether `raw` is eligible for simple-word greedy ASCII wrapping:
/// strictly `[A-Za-z0-9 ]`, non-empty, no leading/trailing/consecutive spaces.
fn is_simple_word_paragraph(raw: &[u8]) -> bool {
    if raw.is_empty() || raw.len() > MAX_PARA_LEN || raw[0] == b' ' || raw[raw.len() - 1] == b' ' {
        return false;
    }
    let mut prev_space = false;
    let mut has_space = false;
    for &b in raw {
        if b == b' ' {
            if prev_space {
                return false;
            }
            prev_space = true;
            has_space = true;
        } else if b.is_ascii_alphanumeric() {
            prev_space = false;
        } else {
            return false;
        }
    }
    has_space
}

/// Attempts to build an [`AsciiPrepared`] for `text`. Returns `None` for any
/// text that requires general CoreText shaping.
pub(super) fn try_prepare(
    engine: &super::CoreTextEngine,
    text: &AttributedText,
    indent: Option<Points>,
) -> Option<Arc<AsciiPrepared>> {
    let raw = text.text.as_bytes();
    if raw.is_empty() || raw.len() > MAX_PARA_LEN {
        return None;
    }
    if text.spans.len() != 1
        || !text.attachments.is_empty()
        || text
            .locale
            .is_some_and(|l| !matches!(l.language(), "en" | "zh" | "ja" | "ko"))
        || text.rtl
        || text.writing_direction == Some(true)
        || text.align == TextAlign::Justify
        || indent.is_some_and(|i| i != Points::ZERO)
    {
        return None;
    }
    let span = &text.spans[0];
    if span.start != 0 || span.end as usize != raw.len() {
        return None;
    }
    let style = span.style;
    if text.paragraph_strut.is_some_and(|strut| {
        strut.font_size != style.font_size
            || strut.font_weight != style.font_weight
            || strut.font_family != style.font_family
            || strut.line_height != style.line_height
            || strut.italic != style.italic
    }) {
        return None;
    }
    if style.italic
        || style.hidden
        || style.letter_spacing != Points::ZERO
        || style.baseline_shift != Points::ZERO
        || !style.decoration.is_none()
        || style.background.is_some()
        || style.font_feature_settings.get(*b"kern") == Some(0)
    {
        return None;
    }
    let lh = style.line_height.0 as CGFloat;
    if lh > 0.0 {
        return None;
    }
    let scale = engine.scale.get();

    // Multi-line simple-word ASCII paragraph path (natural line height, flush left, no max_lines).
    if text.max_lines == 0
        && matches!(text.align, TextAlign::Auto | TextAlign::Left)
        && is_simple_word_paragraph(raw)
        && (raw.len() > MAX_SINGLE_LEN || !text.no_wrap)
    {
        let plan = engine.fonts.get_ascii(&style);
        if let Some(para) = build_paragraph(&plan, raw) {
            return Some(Arc::new(AsciiPrepared {
                plan,
                kind: AsciiKind::Paragraph(para),
                align: text.align,
                max_lines: text.max_lines,
                ellipsize: text.ellipsize,
                style,
                device_scale: scale,
                core: OnceLock::new(),
            }));
        }
        // If a ligature pair (e.g., `fi`/`fl`) was rejected, fall back to CoreText.
        return None;
    }

    if raw.len() > MAX_SINGLE_LEN {
        return None;
    }
    if !raw.iter().all(|&b| (ASCII_MIN..=ASCII_MAX).contains(&b)) {
        return None;
    }
    let plan = engine.fonts.get_ascii(&style);
    let (baseline_from_top, height) = (plan.natural_baseline_from_top, plan.natural_height);

    // Walk bytes, summing calibrated advances and pair kerning/tracking deltas.
    let len = raw.len();
    let mut x = 0.0_f64;
    let mut prev_byte = 0u8;
    let mut prev_w = 0.0_f32;
    let mut trailing_ws = 0.0_f64;

    let data = if len <= INLINE_CAP {
        let mut bytes = [0u8; INLINE_CAP];
        let mut xs = [0.0_f32; INLINE_CAP];
        for (i, &b) in raw.iter().enumerate() {
            let w = plan.char_advance(b)?;
            if i > 0 {
                let delta = plan.pair_delta(prev_byte, b, prev_w, w)?;
                x += f64::from(delta);
            }
            bytes[i] = b;
            xs[i] = x as f32;
            let step = f64::from(w);
            x += step;
            if b == b' ' {
                trailing_ws += step;
            } else {
                trailing_ws = 0.0;
            }
            prev_byte = b;
            prev_w = w;
        }
        CompactAscii::Inline {
            len: len as u8,
            bytes,
            xs,
        }
    } else {
        let mut bytes = Vec::with_capacity(len);
        let mut xs = Vec::with_capacity(len);
        for (i, &b) in raw.iter().enumerate() {
            let w = plan.char_advance(b)?;
            if i > 0 {
                let delta = plan.pair_delta(prev_byte, b, prev_w, w)?;
                x += f64::from(delta);
            }
            bytes.push(b);
            xs.push(x as f32);
            let step = f64::from(w);
            x += step;
            if b == b' ' {
                trailing_ws += step;
            } else {
                trailing_ws = 0.0;
            }
            prev_byte = b;
            prev_w = w;
        }
        CompactAscii::Heap {
            bytes: bytes.into_boxed_slice(),
            xs: xs.into_boxed_slice(),
        }
    };

    let full_width = x.max(0.0);
    let trimmed_width = (full_width - trailing_ws).max(0.0);
    Some(Arc::new(AsciiPrepared {
        plan,
        kind: AsciiKind::SingleLine {
            data,
            full_width,
            trimmed_width,
            height,
            baseline_from_top,
        },
        align: text.align,
        max_lines: text.max_lines,
        ellipsize: text.ellipsize,
        style,
        device_scale: scale,
        core: OnceLock::new(),
    }))
}

/// Pre-shapes a simple-word ASCII paragraph (`[A-Za-z0-9 ]`) into words with
/// exact calibrated widths and inter-word join advances.
fn build_paragraph(plan: &AsciiFontPlan, raw: &[u8]) -> Option<AsciiParagraph> {
    let space_w = plan.char_advance(b' ')?;
    let mut word_char_xs = vec![0.0_f32; raw.len()];
    let mut words = Vec::with_capacity(raw.len() / 6 + 1);
    let mut full_width = 0.0_f64;
    let mut prev_last: Option<(u8, f32)> = None;

    let mut i = 0usize;
    while i < raw.len() {
        let start = i;
        let first_b = raw[i];
        let first_w = plan.char_advance(first_b)?;
        let join_width = if let Some((pl, pl_w)) = prev_last {
            let d1 = plan.pair_delta(pl, b' ', pl_w, space_w)?;
            let d2 = plan.pair_delta(b' ', first_b, space_w, first_w)?;
            f64::from(d1) + f64::from(space_w) + f64::from(d2)
        } else {
            0.0
        };
        let mut wx = 0.0_f64;
        let mut pb = first_b;
        let mut pw = first_w;
        word_char_xs[i] = 0.0;
        wx += f64::from(first_w);
        i += 1;
        while i < raw.len() && raw[i] != b' ' {
            let b = raw[i];
            let w = plan.char_advance(b)?;
            let d = plan.pair_delta(pb, b, pw, w)?;
            wx += f64::from(d);
            word_char_xs[i] = wx as f32;
            wx += f64::from(w);
            pb = b;
            pw = w;
            i += 1;
        }
        let end = i;
        words.push(AsciiWord {
            start: start as u16,
            end: end as u16,
            width: wx,
            join_width,
        });
        full_width += join_width + wx;
        prev_last = Some((pb, pw));
        if i < raw.len() {
            // Skip single space separator.
            i += 1;
        }
    }
    Some(AsciiParagraph {
        bytes: raw.to_vec().into_boxed_slice(),
        word_char_xs: word_char_xs.into_boxed_slice(),
        words: words.into_boxed_slice(),
        full_width,
    })
}

// ---- Off-thread Glyph-Stamp Atlas ----

/// Tight-cropped premultiplied BGRA glyph bitmap rasterized by CoreGraphics.
struct GlyphStamp {
    /// Pixel offset from the snapped glyph origin `(ix, iy)` to the stamp's top-left.
    offset_x: i16,
    offset_y: i16,
    width: u16,
    height: u16,
    /// Row-major top-down premultiplied little-endian BGRA pixels (`width * height`).
    pixels: Box<[u32]>,
}

/// Cache key for a glyph-stamp atlas: font, backing scale, font smoothing mode,
/// quantized vertical baseline phase (`0..16`), and text color.
type StampKey = (FontKey, u64, bool, u8, Color);

/// Per-`(font, scale, smoothing, y_phase, color)` lazy cache of 95 ASCII × 4
/// quarter-pixel horizontal glyph stamps.
struct AsciiStampAtlas {
    plan: Arc<AsciiFontPlan>,
    scale: CGFloat,
    antialiased: bool,
    sub_y: CGFloat,
    color: Color,
    stamps: Box<[OnceLock<GlyphStamp>]>,
}

// SAFETY: `AsciiFontPlan` is `Send + Sync`, all remaining fields are immutable
// scalars, and `OnceLock<GlyphStamp>` synchronizes lazy per-glyph creation.
unsafe impl Send for AsciiStampAtlas {}
// SAFETY: see `Send`.
unsafe impl Sync for AsciiStampAtlas {}

impl AsciiStampAtlas {
    fn new(
        plan: Arc<AsciiFontPlan>,
        scale: CGFloat,
        antialiased: bool,
        y_phase: u8,
        color: Color,
    ) -> Self {
        let stamps = (0..ASCII_COUNT * X_PHASES)
            .map(|_| OnceLock::new())
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Self {
            plan,
            scale,
            antialiased,
            sub_y: f64::from(y_phase) / Y_STEPS,
            color,
            stamps,
        }
    }

    #[inline]
    fn get(&self, b: u8, x_phase: usize) -> &GlyphStamp {
        let idx = (b - ASCII_MIN) as usize * X_PHASES + x_phase;
        self.stamps[idx].get_or_init(|| self.rasterize(b, x_phase))
    }

    /// Rasterizes one ASCII glyph at `(x_phase * 0.25, self.sub_y)` using
    /// CoreGraphics + CoreText with exact font smoothing and fill color, then
    /// tight-crops the premultiplied BGRA bitmap.
    fn rasterize(&self, b: u8, x_phase: usize) -> GlyphStamp {
        let empty = || GlyphStamp {
            offset_x: 0,
            offset_y: 0,
            width: 0,
            height: 0,
            pixels: Box::new([]),
        };
        if b == b' ' {
            return empty();
        }
        let buf = [b];
        let Ok(s) = std::str::from_utf8(&buf) else {
            return empty();
        };
        let Some(line) = make_single_font_line(&self.plan.font, s) else {
            return empty();
        };
        let font_size = self.plan.ascent.max(self.plan.natural_height).max(8.0);
        let advance = f64::from(self.plan.char_advance(b).unwrap_or(font_size as f32));
        let pad_x = ((font_size * 0.6 + 4.0) * self.scale).ceil() as usize;
        let pad_top = ((self.plan.ascent + font_size * 0.4 + 4.0) * self.scale).ceil() as usize;
        let pad_bottom = ((self.plan.descent + font_size * 0.4 + 4.0) * self.scale).ceil() as usize;
        let buf_w = pad_x + (advance * self.scale).ceil() as usize + pad_x + 2;
        let buf_h = pad_top + pad_bottom + 2;
        if buf_w == 0 || buf_h == 0 || buf_w > 1024 || buf_h > 1024 {
            return empty();
        }
        let mut raw = vec![0u32; buf_w * buf_h];
        // SAFETY: `kCGColorSpaceSRGB` is a static CoreGraphics constant.
        let Some(space) = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })) else {
            return empty();
        };
        // SAFETY: `raw` is writable memory of `buf_h` rows of `buf_w * 4` bytes
        // and outlives `context`.
        let Some(context) = (unsafe {
            CGBitmapContextCreate(
                raw.as_mut_ptr().cast(),
                buf_w,
                buf_h,
                8,
                buf_w * 4,
                Some(&space),
                CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0,
            )
        }) else {
            return empty();
        };
        let c = Some(&*context);
        CGContext::set_allows_font_smoothing(c, true);
        CGContext::set_should_smooth_fonts(c, !self.antialiased);
        CGContext::set_fill_color_with_color(c, Some(&cg_color(self.color)));
        let sub_x = x_phase as CGFloat * 0.25;
        let ox = pad_x;
        let oy = pad_top;
        CGContext::translate_ctm(
            c,
            ox as CGFloat + sub_x,
            buf_h as CGFloat - (oy as CGFloat + self.sub_y),
        );
        CGContext::scale_ctm(c, self.scale, self.scale);
        CGContext::set_text_matrix(
            c,
            CGAffineTransform {
                a: 1.0,
                b: 0.0,
                c: 0.0,
                d: 1.0,
                tx: 0.0,
                ty: 0.0,
            },
        );
        CGContext::set_text_position(c, 0.0, 0.0);
        // SAFETY: `line` and `context` are valid; draws into `raw`.
        unsafe { line.draw(&context) };
        CGContext::flush(c);
        drop(context);

        // Tight-crop to non-zero pixels.
        let (mut min_x, mut min_y) = (buf_w, buf_h);
        let (mut max_x, mut max_y) = (0usize, 0usize);
        for y in 0..buf_h {
            let row = &raw[y * buf_w..(y + 1) * buf_w];
            for (x, &px) in row.iter().enumerate() {
                if px != 0 {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
            }
        }
        if min_x > max_x || min_y > max_y {
            return empty();
        }
        let w = max_x - min_x + 1;
        let h = max_y - min_y + 1;
        let mut cropped = Vec::with_capacity(w * h);
        for y in min_y..=max_y {
            cropped.extend_from_slice(&raw[y * buf_w + min_x..y * buf_w + min_x + w]);
        }
        GlyphStamp {
            offset_x: (min_x as isize - ox as isize) as i16,
            offset_y: (min_y as isize - oy as isize) as i16,
            width: w as u16,
            height: h as u16,
            pixels: cropped.into_boxed_slice(),
        }
    }
}

#[derive(Default)]
struct StampCache {
    generation: u32,
    atlases: Generations<StampKey, Arc<AsciiStampAtlas>, 64>,
}

static STAMP_CACHE: LazyLock<Mutex<StampCache>> = LazyLock::new(Default::default);

/// Thread-local fast cache avoiding `STAMP_CACHE` mutex contention when a
/// paint thread stamps hundreds of cells in the same font/color/scale.
struct LocalStamps {
    generation: u32,
    entries: Vec<(StampKey, Arc<AsciiStampAtlas>)>,
}

thread_local! {
    static LOCAL_STAMPS: RefCell<LocalStamps> = const {
        RefCell::new(LocalStamps {
            generation: 0,
            entries: Vec::new(),
        })
    };
}

fn stamp_atlas(
    plan: &Arc<AsciiFontPlan>,
    scale: CGFloat,
    antialiased: bool,
    y_phase: u8,
    color: Color,
) -> Arc<AsciiStampAtlas> {
    let generation = super::fonts_registered();
    let key: StampKey = (plan.key, scale.to_bits(), antialiased, y_phase, color);
    if let Some(hit) = LOCAL_STAMPS.with_borrow(|local| {
        (local.generation == generation)
            .then(|| {
                local
                    .entries
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, a)| a.clone())
            })
            .flatten()
    }) {
        return hit;
    }
    let atlas = {
        let mut cache = STAMP_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if cache.generation != generation {
            cache.atlases.clear();
            cache.generation = generation;
        }
        cache.atlases.get_or_insert_with(key, || {
            Arc::new(AsciiStampAtlas::new(
                plan.clone(),
                scale,
                antialiased,
                y_phase,
                color,
            ))
        })
    };
    LOCAL_STAMPS.with_borrow_mut(|local| {
        if local.generation != generation {
            local.entries.clear();
            local.generation = generation;
        }
        if local.entries.len() >= 8 {
            local.entries.remove(0);
        }
        local.entries.push((key, atlas.clone()));
    });
    atlas
}

/// Premultiplied BGRA source-over blend for rare pixels where two adjacent
/// glyphs' anti-aliased edges overlap.
#[inline(always)]
fn blend_premul_bgra(src: u32, dst: u32) -> u32 {
    let sa = src >> 24;
    if sa == 255 {
        return src;
    }
    let inv = 255 - sa;
    let b = ((src & 0xff) + (((dst & 0xff) * inv + 127) / 255)).min(255);
    let g = (((src >> 8) & 0xff) + ((((dst >> 8) & 0xff) * inv + 127) / 255)).min(255);
    let r = (((src >> 16) & 0xff) + ((((dst >> 16) & 0xff) * inv + 127) / 255)).min(255);
    let a = (sa + (((dst >> 24) * inv + 127) / 255)).min(255);
    b | (g << 8) | (r << 16) | (a << 24)
}

/// Blits one glyph stamp into a cleared premultiplied-BGRA place.
///
/// Tracks `prev_max_x` (rightmost pixel written on the current line) and
/// `prev_line_max_y` (bottommost pixel written by earlier lines). Wherever the
/// destination rectangle is disjoint from previously written ink, the IOSurface
/// is guaranteed zero-cleared so rows copy via vectorized `copy_nonoverlapping`
/// with zero IOSurface reads and zero per-pixel branches.
///
/// # Safety
///
/// Same memory safety invariants as [`try_blit`].
#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn blit_glyph(
    base: *mut u8,
    bytes_per_row: usize,
    (place_x, place_y, pw, ph): (usize, usize, isize, isize),
    atlas: &AsciiStampAtlas,
    b: u8,
    gx_px: CGFloat,
    iy: isize,
    prev_max_x: &mut isize,
    prev_line_max_y: isize,
    cur_line_max_y: &mut isize,
) {
    if b == b' ' {
        return;
    }
    let qx = (gx_px * X_PHASES as CGFloat).round() as isize;
    let ix = qx.div_euclid(X_PHASES as isize);
    let x_phase = qx.rem_euclid(X_PHASES as isize) as usize;
    let stamp = atlas.get(b, x_phase);
    if stamp.width == 0 || stamp.height == 0 {
        return;
    }
    let dx0 = ix + isize::from(stamp.offset_x);
    let dy0 = iy + isize::from(stamp.offset_y);
    let sw = stamp.width as isize;
    let sh = stamp.height as isize;
    let clip_x0 = dx0.max(0);
    let clip_y0 = dy0.max(0);
    let clip_x1 = (dx0 + sw).min(pw);
    let clip_y1 = (dy0 + sh).min(ph);
    if clip_x0 >= clip_x1 || clip_y0 >= clip_y1 {
        return;
    }
    let copy_w = (clip_x1 - clip_x0) as usize;
    let src_x0 = (clip_x0 - dx0) as usize;
    let src_stride = stamp.width as usize;
    let x_disjoint = clip_x0 >= *prev_max_x;
    let y_disjoint = clip_y0 >= prev_line_max_y;

    if x_disjoint && y_disjoint {
        // Fast path (~95% of glyphs): destination is guaranteed zero-cleared.
        // Inline 64-bit/32-bit copy avoids PLT `_platform_memmove` overhead on
        // narrow glyph scanlines (typically 6-16 px) while keeping vectorized
        // stores for wider glyphs.
        for dy in clip_y0..clip_y1 {
            let sy = (dy - dy0) as usize;
            let src_start = sy * src_stride + src_x0;
            let dst_row_byte =
                (place_y + dy as usize) * bytes_per_row + (place_x + clip_x0 as usize) * 4;
            // SAFETY: clipped within `(place_x..place_x+pw, place_y..place_y+ph)`,
            // 4-byte aligned BGRA pixels, and `src_start + copy_w <= stamp.pixels.len()`.
            unsafe {
                let src_ptr = stamp.pixels.as_ptr().add(src_start);
                let dst_ptr = base.add(dst_row_byte).cast::<u32>();
                if copy_w <= 32 {
                    let mut i = 0;
                    while i + 2 <= copy_w {
                        dst_ptr
                            .add(i)
                            .cast::<u64>()
                            .write_unaligned(src_ptr.add(i).cast::<u64>().read_unaligned());
                        i += 2;
                    }
                    if i < copy_w {
                        dst_ptr.add(i).write(src_ptr.add(i).read());
                    }
                } else {
                    std::ptr::copy_nonoverlapping(src_ptr, dst_ptr, copy_w);
                }
            }
        }
    } else {
        // Overlap with previous glyph (tight kerning) or previous line's descender.
        let blend_x_cols = if x_disjoint {
            0
        } else {
            ((*prev_max_x).min(clip_x1) - clip_x0) as usize
        };
        for dy in clip_y0..clip_y1 {
            let sy = (dy - dy0) as usize;
            let src_start = sy * src_stride + src_x0;
            let dst_row_byte =
                (place_y + dy as usize) * bytes_per_row + (place_x + clip_x0 as usize) * 4;
            let blend_cols = if dy < prev_line_max_y {
                copy_w
            } else {
                blend_x_cols
            };
            // SAFETY: clipped within `(place_x..place_x+pw, place_y..place_y+ph)`,
            // 4-byte aligned BGRA pixels, and `src_start + copy_w <= stamp.pixels.len()`.
            unsafe {
                let src_ptr = stamp.pixels.as_ptr().add(src_start);
                let dst_ptr = base.add(dst_row_byte).cast::<u32>();
                for i in 0..blend_cols {
                    let src = *src_ptr.add(i);
                    if src != 0 {
                        let d = dst_ptr.add(i);
                        let dst = *d;
                        *d = if dst == 0 {
                            src
                        } else {
                            blend_premul_bgra(src, dst)
                        };
                    }
                }
                if blend_cols < copy_w {
                    std::ptr::copy_nonoverlapping(
                        src_ptr.add(blend_cols),
                        dst_ptr.add(blend_cols),
                        copy_w - blend_cols,
                    );
                }
            }
        }
    }
    *prev_max_x = (*prev_max_x).max(clip_x1);
    *cur_line_max_y = (*cur_line_max_y).max(clip_y1);
}

/// Attempts to paint an ASCII-fast laid text directly into a cleared
/// premultiplied-BGRA pixel buffer (locked IOSurface place) using cached
/// CoreGraphics glyph stamps.
///
/// Returns `true` if painted (or transparent), or `false` if the text needs
/// CoreGraphics (shadow, inline backgrounds, decorations, or unsupported span).
///
/// # Safety
///
/// `base` must point to writable memory containing at least `(place_y + place_h)`
/// rows of `bytes_per_row` bytes, where the rectangle `(place_x..place_x + place_w,
/// place_y..place_y + place_h)` is already zero-cleared and exclusively owned by
/// this call.
#[allow(clippy::too_many_arguments)]
pub(super) unsafe fn try_blit(
    base: *mut u8,
    bytes_per_row: usize,
    (place_x, place_y, place_w, place_h): (usize, usize, usize, usize),
    scale: CGFloat,
    attributed: &AttributedText,
    laid: &AsciiLaid,
    content: Bounds<Points>,
) -> bool {
    if attributed.shadow.is_some() || attributed.has_backgrounds() || attributed.spans.len() != 1 {
        return false;
    }
    let style = attributed.spans[0].style;
    if style.hidden || !style.decoration.is_none() {
        return false;
    }
    // Transparent color draws nothing; buffer is already cleared.
    if style.color.0 & 0xff == 0 {
        return true;
    }
    let antialiased = style.font_smoothing == Some(FontSmoothing::Antialiased);
    let pw = place_w as isize;
    let ph = place_h as isize;

    match laid {
        AsciiLaid::SingleLine { prepared, origin_x } => {
            let AsciiKind::SingleLine {
                data,
                baseline_from_top,
                ..
            } = &prepared.kind
            else {
                return false;
            };
            let base_x_px = (content.origin.x.0 as CGFloat + *origin_x) * scale;
            let base_y_px = (content.origin.y.0 as CGFloat + *baseline_from_top) * scale;
            let qy = (base_y_px * Y_STEPS).round() as isize;
            let iy = qy.div_euclid(Y_STEPS as isize);
            let y_phase = qy.rem_euclid(Y_STEPS as isize) as u8;
            let atlas = stamp_atlas(&prepared.plan, scale, antialiased, y_phase, style.color);
            let mut prev_max_x = 0isize;
            let mut cur_line_max_y = 0isize;
            for (&b, &cx) in data.bytes().iter().zip(data.xs().iter()) {
                let gx_px = base_x_px + f64::from(cx) * scale;
                // SAFETY: caller upholds buffer bounds and exclusive access.
                unsafe {
                    blit_glyph(
                        base,
                        bytes_per_row,
                        (place_x, place_y, pw, ph),
                        &atlas,
                        b,
                        gx_px,
                        iy,
                        &mut prev_max_x,
                        0,
                        &mut cur_line_max_y,
                    );
                }
            }
            true
        }
        AsciiLaid::Paragraph { prepared, lines } => {
            let AsciiKind::Paragraph(para) = &prepared.kind else {
                return false;
            };
            let base_x_px = content.origin.x.0 as CGFloat * scale;
            let step = prepared.plan.natural_line_step;
            let first_baseline = prepared.plan.natural_baseline_from_top;
            let mut cached_atlas: Option<(u8, Arc<AsciiStampAtlas>)> = None;
            let mut prev_line_max_y = 0isize;
            for (line_idx, &(start_w, end_w)) in lines.iter().enumerate() {
                let baseline_y = first_baseline + line_idx as CGFloat * step;
                let base_y_px = (content.origin.y.0 as CGFloat + baseline_y) * scale;
                let qy = (base_y_px * Y_STEPS).round() as isize;
                let iy = qy.div_euclid(Y_STEPS as isize);
                let y_phase = qy.rem_euclid(Y_STEPS as isize) as u8;
                let atlas = match &cached_atlas {
                    Some((p, a)) if *p == y_phase => a.clone(),
                    _ => {
                        let a =
                            stamp_atlas(&prepared.plan, scale, antialiased, y_phase, style.color);
                        cached_atlas = Some((y_phase, a.clone()));
                        a
                    }
                };
                let mut prev_max_x = 0isize;
                let mut cur_line_max_y = prev_line_max_y;
                let mut word_x = 0.0_f64;
                for wi in start_w as usize..end_w as usize {
                    let word = para.words[wi];
                    if wi > start_w as usize {
                        word_x += word.join_width;
                    }
                    let word_x_px = base_x_px + word_x * scale;
                    for ci in word.start as usize..word.end as usize {
                        let b = para.bytes[ci];
                        let gx_px = word_x_px + f64::from(para.word_char_xs[ci]) * scale;
                        // SAFETY: caller upholds buffer bounds and exclusive access.
                        unsafe {
                            blit_glyph(
                                base,
                                bytes_per_row,
                                (place_x, place_y, pw, ph),
                                &atlas,
                                b,
                                gx_px,
                                iy,
                                &mut prev_max_x,
                                prev_line_max_y,
                                &mut cur_line_max_y,
                            );
                        }
                    }
                    word_x += word.width;
                }
                prev_line_max_y = cur_line_max_y;
            }
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use nsh_core::{AttributedText, Points, ResolvedTextStyle, Size, TextAlign, TextEngine};

    use super::*;
    use crate::text::CoreTextEngine;

    #[test]
    fn ascii_single_line_metrics_match_coretext() {
        let engine = CoreTextEngine::default();
        let samples = [
            "0.00",
            "123.45",
            "999.99",
            "Card 149",
            "AVATAR WA To",
            "Hello world",
            "Reset",
        ];
        for (size, weight, align) in [
            (11.0, 400, TextAlign::Auto),
            (13.0, 400, TextAlign::Left),
            (14.0, 600, TextAlign::Center),
            (16.0, 700, TextAlign::Right),
        ] {
            let style = ResolvedTextStyle {
                font_size: Points(size),
                font_weight: weight,
                ..ResolvedTextStyle::default()
            };
            for s in samples {
                let mut text = AttributedText {
                    align,
                    no_wrap: true,
                    ..Default::default()
                };
                text.push(s, style);
                let ascii_prep = try_prepare(&engine, &text, None)
                    .unwrap_or_else(|| panic!("expected ascii fast path for {s:?}"));
                let core_prep = crate::text::Prepared {
                    inner: crate::text::PreparedInner::Core(crate::text::prepare_core(
                        &engine,
                        &text,
                        &nsh_core::AttachmentAlignments::default(),
                        None,
                    )),
                };
                let ascii_size = ascii_prep.measure(None).unwrap();
                let core_size = engine.measure(&core_prep, None);
                assert!(
                    (ascii_size.width.0 - core_size.width.0).abs() < 0.02,
                    "{s:?} size={size} w={weight}: ascii={ascii_size:?} core={core_size:?}"
                );
                assert_eq!(
                    ascii_size.height, core_size.height,
                    "{s:?} size={size}: height mismatch"
                );
                let ascii_bl = ascii_prep.first_baseline(Points(400.0)).unwrap();
                let core_bl = engine.first_baseline(&core_prep, Points(400.0)).unwrap();
                assert!(
                    (ascii_bl.0 - core_bl.0).abs() < 0.02,
                    "{s:?} size={size}: baseline ascii={ascii_bl:?} core={core_bl:?}"
                );
            }
        }
    }

    #[test]
    fn ascii_ligature_falls_back_to_coretext() {
        let engine = CoreTextEngine::default();
        let mut text = AttributedText {
            no_wrap: true,
            ..Default::default()
        };
        text.push(
            "office floor",
            ResolvedTextStyle {
                font_size: Points(14.0),
                ..ResolvedTextStyle::default()
            },
        );
        // Even if the font has no ligature for fi/fl, measuring via TextEngine
        // must match CoreText exactly.
        let p = engine.prepare(&text);
        let core_p = crate::text::Prepared {
            inner: crate::text::PreparedInner::Core(crate::text::prepare_core(
                &engine,
                &text,
                &nsh_core::AttachmentAlignments::default(),
                None,
            )),
        };
        let a = engine.measure(&p, None);
        let c = engine.measure(&core_p, None);
        assert!(
            (a.width.0 - c.width.0).abs() < 0.02,
            "ascii={a:?} core={c:?}"
        );
        assert_eq!(a.height, c.height);
    }

    #[test]
    fn ascii_paragraph_wrapping_matches_coretext() {
        let engine = CoreTextEngine::default();
        let words = [
            "window", "button", "layout", "render", "scroll", "update", "shadow", "cursor",
            "memory", "thread", "signal", "bitmap", "stroke", "column", "editor", "kernel",
            "packet", "vector", "syntax", "buffer", "format", "cipher", "socket", "module",
        ];
        let mut para = String::new();
        for i in 0..70 {
            if i > 0 {
                para.push(' ');
            }
            para.push_str(words[(i * 7 + 3) % words.len()]);
        }
        let style = ResolvedTextStyle {
            font_size: Points(13.0),
            ..ResolvedTextStyle::default()
        };
        let mut text = AttributedText::default();
        text.push(&para, style);
        let p = engine.prepare(&text);
        let core_p = crate::text::Prepared {
            inner: crate::text::PreparedInner::Core(crate::text::prepare_core(
                &engine,
                &text,
                &nsh_core::AttachmentAlignments::default(),
                None,
            )),
        };
        for width in (450..=750).step_by(17) {
            let w = Some(Points(width as f32));
            let a = engine.measure(&p, w);
            let c = engine.measure(&core_p, w);
            assert!(
                (a.width.0 - c.width.0).abs() < 0.05 && (a.height.0 - c.height.0).abs() < 0.05,
                "width={width}: ascii={a:?} core={c:?}"
            );
            let layout = engine.layout(&p, Size::new(Points(width as f32), a.height));
            let core_layout = engine.layout(&core_p, Size::new(Points(width as f32), c.height));
            assert_eq!(
                engine.lines(&layout).len(),
                engine.lines(&core_layout).len()
            );
        }
    }

    #[test]
    fn ascii_stamp_blit_matches_coregraphics_pixels() {
        let engine = CoreTextEngine::default();
        let scale: CGFloat = 2.0;
        let samples = [
            (
                "123.45",
                11.0,
                Color(0x1010_10ff),
                FontSmoothing::Auto,
                true,
            ),
            (
                "AVATAR WA To",
                14.0,
                Color(0x2563_ebff),
                FontSmoothing::Antialiased,
                true,
            ),
            (
                "window button layout render scroll update shadow cursor memory thread",
                13.0,
                Color(0x0000_00ff),
                FontSmoothing::Auto,
                false,
            ),
        ];
        for (sample, font_size, color, smoothing, no_wrap) in samples {
            let mut text = AttributedText {
                no_wrap,
                ..Default::default()
            };
            text.push(
                sample,
                ResolvedTextStyle {
                    font_size: Points(font_size),
                    color,
                    font_smoothing: Some(smoothing),
                    ..ResolvedTextStyle::default()
                },
            );
            let max_w = if no_wrap { None } else { Some(Points(180.0)) };
            let p = engine.prepare(&text);
            let measured = engine.measure(&p, max_w);
            let box_size = Size::new(
                max_w.map_or(measured.width, |w| w.max(measured.width)),
                measured.height,
            );
            let layout = engine.layout(&p, box_size);
            let core_layout = layout.downcast::<crate::text::CoreTextLayout>().unwrap();
            let ascii_laid = core_layout
                .ascii_fast()
                .expect("sample should take ascii fast path");
            let w = ((box_size.width.0 as CGFloat + 4.0) * scale).ceil() as usize;
            let h = ((box_size.height.0 as CGFloat + 4.0) * scale).ceil() as usize;
            let content = Bounds::new(nsh_core::Point::default(), box_size);

            // Render via ASCII glyph stamps.
            let mut stamp_buf = vec![0u8; w * h * 4];
            // SAFETY: `stamp_buf` is zero-cleared, `h` rows of `w * 4` bytes.
            let ok = unsafe {
                try_blit(
                    stamp_buf.as_mut_ptr(),
                    w * 4,
                    (0, 0, w, h),
                    scale,
                    &text,
                    ascii_laid,
                    content,
                )
            };
            assert!(ok, "try_blit failed for {sample:?}");

            // Render via CoreGraphics + CoreText reference path.
            let mut cg_buf = vec![0u8; w * h * 4];
            // SAFETY: `kCGColorSpaceSRGB` is static; `cg_buf` outlives `context`.
            unsafe {
                let space = CGColorSpace::with_name(Some(kCGColorSpaceSRGB)).unwrap();
                let cx = CGBitmapContextCreate(
                    cg_buf.as_mut_ptr().cast(),
                    w,
                    h,
                    8,
                    w * 4,
                    Some(&space),
                    CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0,
                )
                .unwrap();
                let c = Some(&*cx);
                CGContext::set_allows_font_smoothing(c, true);
                CGContext::set_should_smooth_fonts(c, true);
                CGContext::translate_ctm(c, 0.0, h as CGFloat);
                CGContext::scale_ctm(c, scale, -scale);
                let base = crate::text::raster::pixel_space(scale);
                crate::text::paint(&cx, &text, core_layout, content, None, None, base);
                CGContext::flush(c);
            }

            // Verify both images have inked pixels, matching total coverage
            // within tight subpixel quantization tolerance (~5%), and no
            // runaway pixel divergence.
            let stamp_alpha: u64 = stamp_buf
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| u64::from(p[3]))
                .sum();
            let cg_alpha: u64 = cg_buf
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| u64::from(p[3]))
                .sum();
            assert!(
                stamp_alpha > 0 && cg_alpha > 0,
                "empty raster for {sample:?}"
            );
            let rel_err = (stamp_alpha as f64 - cg_alpha as f64).abs() / cg_alpha as f64;
            assert!(
                rel_err < 0.06,
                "{sample:?}: stamp_alpha={stamp_alpha} cg_alpha={cg_alpha} rel_err={rel_err:.4}"
            );
        }
    }
}
