//! The language DirectWrite takes a text's fonts by.
//!
//! DirectWrite has fonts for Han characters by the full name of a Chinese
//! language, Japanese and Korean. By any other it takes what it finds from a
//! Japanese font and the rest from a Taiwanese one, so a line of Chinese in an
//! English app was set in both. There the Han characters the app's own fonts
//! lack are given the user's language ([`han_runs`]). Those a font has keep the
//! app's: some draw a character in several ways, by the language.

use std::{
    cell::{OnceCell, RefCell},
    ops::{Deref, Range},
};

use nsh_core::platform::Locale;
use windows::{
    Win32::Graphics::DirectWrite::{
        DWRITE_FONT_FEATURE_TAG_LOCALIZED_FORMS, DWRITE_FONT_STRETCH_NORMAL,
        DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_SCRIPT_ANALYSIS,
        DWRITE_SCRIPT_PROPERTIES, IDWriteFont, IDWriteFontFace, IDWriteTextAnalyzer2,
        IDWriteTextLayout,
    },
    core::{HSTRING, Interface},
};

use super::{ResolvedFamily, font_has_char, range};

/// No Han character comes before it.
const FIRST: u16 = 0x3000;

/// The most runs a text is given if fewer look the same: DirectWrite goes
/// through them for each piece of text it sets, so that hundreds cost more than
/// they save.
const FEW: usize = 32;

/// DirectWrite's name of `locale`, none being the system's choice.
pub(crate) fn locale_name(locale: Option<Locale>) -> HSTRING {
    match locale.as_ref().map(Locale::as_str) {
        None => HSTRING::new(),
        // By this alone it has no fonts for them.
        Some("zh") => HSTRING::from("zh-CN"),
        Some(name) => HSTRING::from(name),
    }
}

/// Whether DirectWrite has fonts for Han characters by `locale`.
pub(crate) fn has_han_fonts(locale: Locale) -> bool {
    matches!(locale.language(), "zh" | "ja" | "ko")
}

/// The Han characters of `text` that are given the user's language
/// ([`crate::system::han_language`]) in an app of `locale`, in runs: those that
/// the app's own fonts lack. `spans` has the end of each span of the text, and
/// its fonts. Many runs of a span are joined over the characters that look the
/// same in both languages.
///
/// There are none when `locale` has fonts for them, or is not known, as in a
/// canvas. A paragraph with kana is Japanese and has none either: DirectWrite
/// sets it in a Japanese font in any app.
pub(crate) fn han_runs<F: Deref<Target = HanFonts>>(
    text: &[u16],
    locale: Option<Locale>,
    spans: impl Iterator<Item = (u32, F)> + Clone,
) -> Vec<(u32, u32)> {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    // Most texts have nothing from there on. The compiler vectorizes `max`, not `all`.
    if locale.is_none_or(has_han_fonts) || text.iter().copied().max() < Some(FIRST) {
        return runs;
    }
    let mut at = 0;
    for (end, fonts) in spans.clone() {
        at = fonts.add_lacked(text, at..end, &mut runs);
    }
    if runs.len() > FEW {
        let (mut spans, mut span) = (spans, None);
        runs.dedup_by(|next, last| {
            if span.as_ref().is_none_or(|(end, _)| *end <= last.1) {
                span = spans.find(|(end, _)| *end > last.1);
            }
            let joined = span.as_ref().is_some_and(|(end, fonts)| {
                next.0 <= *end && fonts.alike(&text[last.1 as usize..next.0 as usize])
            });
            if joined {
                last.1 = next.1;
            }
            joined
        });
    }
    runs
}

/// Whether `c` is a kana, half-width ones too. Not the marks after them in
/// Unicode, which Chinese names borrow (`・`).
fn is_kana(c: char) -> bool {
    matches!(c, '\u{3041}'..='\u{30FA}' | '\u{FF66}'..='\u{FF9F}')
}

/// Whether `c` is a Han character, or a full-width form set among them.
///
/// Not the marks of CJK Symbols and Punctuation (`。`, `《`): Japanese and
/// Chinese fonts have them in different widths, and a code editor adds up
/// the widths of characters measured alone. A mark must take the same font
/// alone as in a line.
fn is_han(c: char) -> bool {
    matches!(
        c,
        '々' | '〇'
            | '\u{3400}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{FF01}'..='\u{FF60}'
            | '\u{FFE0}'..='\u{FFE6}'
            | '\u{20000}'..='\u{3FFFF}'
    )
}

fn is_selector(c: char) -> bool {
    matches!(c, '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}')
}

/// A Han character that none of the fonts has.
const LACKED: u64 = 0b01;
/// Any other character: it keeps the app's language.
const KEPT: u64 = 0b10;
/// Of those, a Han character that is known to look the same in the user's.
const ALIKE: u64 = 0b11;

/// What the characters of texts are to some fonts: one of the three, or not
/// known yet (0).
#[derive(Debug)]
struct Known {
    /// The block of each 512 characters of the planes with Han characters.
    /// Those of which none is known have the first, which stays empty.
    places: [u16; 512],
    /// Two bits for each of 512 characters.
    blocks: Vec<[u64; 16]>,
}

impl Known {
    #[inline]
    fn get(&self, c: u32) -> u64 {
        let at = c as usize;
        let place = self.places.get(at / 512).copied().unwrap_or_default();
        self.blocks[usize::from(place)][at / 32 % 16] >> (at % 32 * 2) & 0b11
    }

    /// Keeps what `c` is, but for emoji: their plane has no Han characters.
    fn learn(&mut self, c: char, is: u64) {
        let at = c as usize;
        if at > 0xFFFF && !is_han(c) {
            return;
        }
        let place = &mut self.places[at / 512];
        if *place == 0 {
            *place = self.blocks.len() as u16;
            self.blocks.push(Default::default());
        }
        self.blocks[usize::from(*place)][at / 32 % 16] |= is << (at % 32 * 2);
    }
}

/// The fonts an app names for a text, and their Han characters.
#[derive(Debug)]
pub(super) struct HanFonts {
    fonts: Vec<IDWriteFont>,
    /// To ask DirectWrite at every layout made that of a long text an eighth
    /// slower.
    known: RefCell<Box<Known>>,
    forms: OnceCell<Option<Forms>>,
}

impl HanFonts {
    /// Of the `fonts` of an app's families in the weight and style of a text.
    pub(super) fn new(fonts: &[IDWriteFont]) -> Self {
        let mut all = fonts.to_vec();
        let (weight, style) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL);
        for font in fonts {
            // DirectWrite takes what a font lacks from its family's regular one.
            // SAFETY: COM calls on a live font.
            unsafe {
                if (font.GetWeight(), font.GetStyle()) != (weight, style)
                    && let Ok(family) = font.GetFontFamily()
                {
                    let regular =
                        family.GetFirstMatchingFont(weight, DWRITE_FONT_STRETCH_NORMAL, style);
                    all.extend(regular);
                }
            }
        }
        let known = Known {
            places: [0; 512],
            blocks: vec![Default::default()],
        };
        Self {
            fonts: all,
            known: RefCell::new(Box::new(known)),
            forms: OnceCell::new(),
        }
    }

    /// Adds the Han characters in `span` of `text` that none of the fonts has to
    /// `runs`. Returns the span's end, or that of a Japanese paragraph after it.
    fn add_lacked(&self, text: &[u16], span: Range<u32>, runs: &mut Vec<(u32, u32)>) -> u32 {
        let known = &mut **self.known.borrow_mut();
        // What is known of a character that is one unit.
        let is_at = |known: &Known, at: u32| match text[at as usize] {
            ..FIRST => KEPT,
            unit => known.get(unit.into()),
        };
        let mut at = span.start;
        while at < span.end {
            let (is, mut end) = (is_at(known, at), at + 1);
            let mut lacked = is == LACKED;
            if is == 0 {
                let (before, rest) = text.split_at(at as usize);
                let c = char::decode_utf16(rest.iter().copied()).next();
                let c = c.and_then(Result::ok).unwrap_or_default();
                if is_kana(c) {
                    // The paragraph is Japanese.
                    let ends = |unit: &u16| matches!(unit, 0x0A | 0x0D | 0x2029);
                    let start = before.iter().rposition(ends).map_or(0, |end| end + 1);
                    runs.truncate(runs.partition_point(|run| run.0 < start as u32));
                    at += rest.iter().position(ends).unwrap_or(rest.len()) as u32;
                    continue;
                }
                lacked = if is_selector(c) {
                    // One font has a character with its variation selector.
                    runs.last().is_some_and(|last| last.1 == at)
                } else {
                    self.lack(c, known)
                };
                end = at + c.len_utf16() as u32;
            }
            // Most characters are as the one before.
            if lacked {
                while end < span.end && is_at(known, end) == LACKED {
                    end += 1;
                }
                match runs.last_mut() {
                    Some(last) if last.1 == at => last.1 = end,
                    _ => runs.push((at, end)),
                }
            } else {
                while end < span.end && is_at(known, end) & KEPT != 0 {
                    end += 1;
                }
            }
            at = end;
        }
        at
    }

    /// Whether `c` is a Han character that none of the fonts has.
    fn lack(&self, c: char, known: &mut Known) -> bool {
        let code = c.into();
        match known.get(code) {
            0 => {
                let lacked = is_han(c) && !self.fonts.iter().any(|font| font_has_char(font, code));
                known.learn(c, if lacked { LACKED } else { KEPT });
                lacked
            }
            is => is == LACKED,
        }
    }

    /// Whether `text` has only Han characters that a font has and draws alike in
    /// the user's language.
    fn alike(&self, text: &[u16]) -> bool {
        let known = &mut **self.known.borrow_mut();
        char::decode_utf16(text.iter().copied()).all(|c| {
            let c = c.unwrap_or_default();
            let is = known.get(c.into());
            if is != KEPT || !is_han(c) {
                return is == ALIKE;
            }
            let forms = self.forms.get_or_init(|| Forms::new(&self.fonts));
            let alike = forms.as_ref().is_some_and(|forms| forms.alike(c));
            if alike {
                known.learn(c, ALIKE);
            }
            alike
        })
    }
}

/// Which Han characters of some fonts the user's language changes.
#[derive(Debug)]
struct Forms {
    faces: Vec<IDWriteFontFace>,
    analyzer: IDWriteTextAnalyzer2,
    /// DirectWrite's number of their script.
    han: DWRITE_SCRIPT_ANALYSIS,
    language: HSTRING,
}

impl Forms {
    fn new(fonts: &[IDWriteFont]) -> Option<Self> {
        // SAFETY: COM calls with a local out value.
        unsafe {
            let analyzer = crate::gfx::dwrite().CreateTextAnalyzer().ok()?;
            let analyzer: IDWriteTextAnalyzer2 = analyzer.cast().ok()?;
            let mut han = DWRITE_SCRIPT_ANALYSIS::default();
            let mut script = DWRITE_SCRIPT_PROPERTIES::default();
            while script.isoScriptCode != u32::from_le_bytes(*b"Hani") {
                han.script += 1;
                analyzer.GetScriptProperties(han, &mut script).ok()?;
            }
            Some(Self {
                faces: fonts.iter().flat_map(|f| f.CreateFontFace()).collect(),
                analyzer,
                han,
                language: locale_name(Some(crate::system::han_language())),
            })
        }
    }

    fn alike(&self, c: char) -> bool {
        self.faces.iter().all(|face| {
            let (mut glyph, mut changes) = (0, 0);
            // SAFETY: COM calls for one character, with room for its glyph and the answer.
            unsafe {
                face.GetGlyphIndices(&c.into(), 1, &mut glyph).is_ok()
                    && self
                        .analyzer
                        .CheckTypographicFeature(
                            face,
                            self.han,
                            &self.language,
                            DWRITE_FONT_FEATURE_TAG_LOCALIZED_FORMS,
                            1,
                            &glyph,
                            &mut changes,
                        )
                        .is_ok()
                    && changes == 0
            }
        })
    }
}

/// Gives the Han characters of `layout`'s `text` that the fonts of `family` lack
/// the user's language ([`han_runs`]); its format has the app's, `locale`.
pub(crate) fn set_han_language(
    layout: &IDWriteTextLayout,
    text: &[u16],
    locale: Option<Locale>,
    family: &ResolvedFamily,
) {
    let all = (text.len() as u32, family.han());
    set_language_of(layout, han_runs(text, locale, std::iter::once(all)));
}

/// Gives `runs` of `layout` the user's language.
pub(super) fn set_language_of(
    layout: &IDWriteTextLayout,
    runs: impl IntoIterator<Item = (u32, u32)>,
) {
    let mut name = None;
    for (start, end) in runs {
        let name = name.get_or_insert_with(|| locale_name(Some(crate::system::han_language())));
        // SAFETY: a COM call on a live layout, with a range of its text.
        let _ = unsafe { layout.SetLocaleName(&*name, range(start, end)) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs(text: &str, app: &str) -> Vec<String> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut fonts = HanFonts::new(&[]);
        // The app's own fonts have two of the characters, one in several ways.
        fonts.known.get_mut().learn('自', ALIKE);
        fonts.known.get_mut().learn('角', KEPT);
        fonts.forms = OnceCell::from(None);
        let all = units.len() as u32;
        let in_spans = |ends: &[u32]| {
            let spans = ends.iter().map(|end| (*end, &fonts));
            han_runs(&units, Locale::parse(app), spans)
        };
        let han = in_spans(&[all]);
        for end in 1..all {
            assert_eq!(
                in_spans(&[end, all]),
                han,
                "{text} in spans of {end} and the rest"
            );
        }
        han.into_iter()
            .map(|(start, end)| String::from_utf16(&units[start as usize..end as usize]).unwrap())
            .collect()
    }

    #[test]
    fn han_characters_take_the_users_language_where_the_app_has_none() {
        assert_eq!(runs("A 选，①“直骨”。", "en"), ["选，", "直骨"]);
        assert_eq!(runs("选自直角骨", "en"), ["选", "直", "骨"]);
        assert_eq!(
            runs("佐々木 𠮷 葛\u{E0100}城", "tr"),
            ["佐々木", "𠮷", "葛\u{E0100}城"]
        );
        // The paragraph with kana is Japanese.
        assert_eq!(runs("直骨\n東京タワー\r\n直", "en"), ["直骨", "直"]);
        assert_eq!(runs("自タ直\n自直", "en"), ["直"]);
        assert!(runs("½ é, Привет", "en").is_empty());
        for app in ["zh", "zh-Hant-TW", "ja", "ko-KR"] {
            assert!(runs("选", app).is_empty(), "{app}");
        }
    }

    #[test]
    fn many_runs_are_joined_over_what_looks_the_same() {
        let text = "选自".repeat(40);
        let joined = text.trim_end_matches('自');
        assert_eq!(runs(&format!("{text}角选自直"), "en"), [joined, "选自直"]);
    }
}
