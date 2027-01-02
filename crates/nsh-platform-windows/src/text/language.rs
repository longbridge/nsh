//! The language DirectWrite takes a text's fonts by.
//!
//! DirectWrite has fonts for Han characters by the full name of a Chinese
//! language, Japanese and Korean. By any other it takes what it finds from a
//! Japanese font and the rest from a Taiwanese one, so a line of Chinese in an
//! English app was set in both. There its Han characters are given the user's
//! language, and everything else keeps the app's.
//!
//! Some fonts draw a Han character by the language too. Where the app brings such
//! a font and the fonts of a paragraph have all of its Han characters, it takes
//! none of the system's. It keeps the app's language, and with it the shapes that
//! the app chose the font for ([`HanFonts`]).

use std::{cell::RefCell, ops::Range, rc::Rc, sync::OnceLock};

use nsh_core::{ResolvedTextStyle, platform::Locale};
use windows::{
    Win32::Graphics::DirectWrite::{IDWriteFont, IDWriteTextAnalyzer1, IDWriteTextLayout},
    core::{BOOL, HSTRING, Interface, Result, h, w},
};

use super::{
    ResolvedFamily, custom_collection, find_matching_font, font_generation, font_has_char, range,
    system_collection,
};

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

/// A run of Han characters that need another language than the app's.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HanRun {
    pub(crate) start: u32,
    pub(crate) end: u32,
    /// Its paragraph keeps the shapes of the app's language: the fonts have all of
    /// its Han characters ([`HanFonts`]). Others take the user's language.
    pub(super) own: bool,
}

/// The Han characters of `text` in an app of `locale`, in runs; none when that has
/// fonts for them, or is not known, as in a canvas. They take the fonts of the
/// user's language ([`crate::system::han_language`]), but for the paragraphs whose
/// own fonts have them all (`are_own`, by a paragraph's runs). A paragraph with
/// kana is Japanese and has none either: DirectWrite sets it in a Japanese font in
/// any app.
pub(crate) fn han_runs(
    text: &[u16],
    locale: Option<Locale>,
    mut are_own: impl FnMut(&[HanRun]) -> bool,
) -> Vec<HanRun> {
    let mut runs: Vec<HanRun> = Vec::new();
    // Most texts have nothing from there on. The compiler vectorizes `max`, not `all`.
    if locale.is_none_or(has_han_fonts) || text.iter().copied().max() < Some(0x3000) {
        return runs;
    }
    let mut at = 0;
    for paragraph in text.split_inclusive(|unit| matches!(unit, 0x0A | 0x0D | 0x2029)) {
        let end = at + paragraph.len() as u32;
        if !paragraph.iter().any(|&unit| is_kana(unit)) {
            let before = runs.len();
            for c in char::decode_utf16(paragraph.iter().copied()) {
                let c = c.unwrap_or(char::REPLACEMENT_CHARACTER);
                let next = at + c.len_utf16() as u32;
                match runs.last_mut() {
                    // One font has a character with its variation selector.
                    Some(last) if last.end == at && (is_han(c) || is_selector(c)) => {
                        last.end = next;
                    }
                    _ if is_han(c) => runs.push(HanRun {
                        start: at,
                        end: next,
                        own: false,
                    }),
                    _ => {}
                }
                at = next;
            }
            let its = &mut runs[before..];
            if !its.is_empty() && are_own(its) {
                its.iter_mut().for_each(|run| run.own = true);
            }
        }
        at = end;
    }
    // Alone they stay in the app's language.
    if let [run] = runs[..]
        && run.own
        && run.end - run.start == at
    {
        runs.clear();
    }
    runs
}

/// Whether `unit` is a kana, half-width ones too. Not the marks after them in
/// Unicode, which Chinese names borrow (`・`).
fn is_kana(unit: u16) -> bool {
    matches!(unit, 0x3041..=0x30FA | 0xFF66..=0xFF9F)
}

/// Whether `c` is a Han character, or a full-width form set among them. A font
/// draws it one em wide in the forms of every language.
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

/// Gives `runs` of `layout` their language.
pub(super) fn set_language_of(layout: &IDWriteTextLayout, runs: impl IntoIterator<Item = HanRun>) {
    static USERS: OnceLock<HSTRING> = OnceLock::new();
    for run in runs {
        let language = if run.own {
            // A name of their own for the same shapes: DirectWrite shapes what follows in
            // one language together, and Latin takes longer together with a Han character
            // that needs no shaping.
            h!("en-x-han")
        } else {
            USERS.get_or_init(|| locale_name(Some(crate::system::han_language())))
        };
        // SAFETY: a COM call on a live layout, with a range of its text.
        let _ = unsafe { layout.SetLocaleName(language, range(run.start, run.end)) };
    }
}

/// Gives the Han characters of `text`, a `layout` in `family` and `style`, their
/// language. Its format has the app's, `locale`.
pub(crate) fn set_han_language(
    layout: &IDWriteTextLayout,
    text: &[u16],
    locale: Option<Locale>,
    family: &ResolvedFamily,
    style: &ResolvedTextStyle,
) {
    let runs = han_runs(text, locale, |runs| {
        let fonts = family.han(style);
        fonts.is_some_and(|fonts| runs.iter().all(|run| fonts.have(text, run.start..run.end)))
    });
    set_language_of(layout, runs);
}

/// A family an app names for a text, and whether the app brings it.
type Family = (HSTRING, bool);

/// The fonts of a text's families, where one of them draws Han characters by the
/// language (OpenType's `locl`).
///
/// Only those the app brings are asked: none that comes with Windows does, and the
/// first text in one would take a twentieth longer.
#[derive(Debug)]
pub(super) struct HanFonts {
    fonts: Vec<IDWriteFont>,
    /// A bit for each character from U+4E00 to U+9FFF that one of them has, and a bit
    /// for each that none has, as far as they were asked: to ask for all of a long
    /// text takes a twentieth of its layout.
    known: RefCell<[[u64; 2]; 328]>,
}

impl HanFonts {
    /// Those of a text's families, the `first` and the `others`, for `style`. Looked
    /// up once per set of registered fonts.
    pub(super) fn of(
        first: (&HSTRING, bool),
        others: &[Family],
        style: &ResolvedTextStyle,
    ) -> Option<Rc<Self>> {
        type Asked = (Vec<Family>, (u16, bool), Option<Rc<HanFonts>>);
        thread_local! {
            static ASKED: RefCell<(u64, Vec<Asked>)> = const { RefCell::new((0, Vec::new())) };
        }
        if !first.1 && !others.iter().any(|family| family.1) {
            return None;
        }
        let look = (style.font_weight, style.italic);
        let generation = font_generation();
        ASKED.with_borrow_mut(|(seen, asked)| {
            if *seen != generation {
                asked.clear();
                *seen = generation;
            }
            let known = asked.iter().find(|(named, looks, _)| {
                *looks == look && (&named[0].0, named[0].1) == first && named[1..] == *others
            });
            if let Some((.., fonts)) = known {
                return fonts.clone();
            }
            let mut families = vec![(first.0.clone(), first.1)];
            families.extend_from_slice(others);
            let fonts = Self::find(&families, look).map(Rc::new);
            asked.push((families, look, fonts.clone()));
            fonts
        })
    }

    fn find(families: &[Family], (weight, italic): (u16, bool)) -> Option<Self> {
        let font = |(name, registered): &Family| {
            let collection = match registered {
                true => custom_collection(),
                false => system_collection(),
            };
            find_matching_font(&collection?, &name.to_string_lossy(), weight, italic)
        };
        let mut registered = families.iter().filter(|family| family.1).filter_map(font);
        let by_language = registered.any(|font| is_shaped(&font).unwrap_or_default());
        by_language.then(|| Self {
            fonts: families.iter().filter_map(font).collect(),
            known: RefCell::new([[0; 2]; 328]),
        })
    }

    /// Whether they have all of `range` of `text`, Han characters.
    pub(super) fn have(&self, text: &[u16], range: Range<u32>) -> bool {
        let text = &text[range.start as usize..range.end as usize];
        let mut known = self.known.borrow_mut();
        char::decode_utf16(text.iter().copied()).all(|c| {
            let c = c.unwrap_or(char::REPLACEMENT_CHARACTER);
            let at = u32::from(c).wrapping_sub(0x4E00);
            let (known, bit) = (known.get_mut(at as usize / 64), 1 << (at % 64));
            match &known {
                Some([has, _]) if has & bit != 0 => return true,
                Some([_, lacks]) if lacks & bit != 0 => return false,
                _ if is_selector(c) => return true,
                _ => {}
            }
            let has = self.fonts.iter().any(|font| font_has_char(font, c.into()));
            if let Some([had, lacked]) = known {
                *(if has { had } else { lacked }) |= bit;
            }
            has
        })
    }
}

/// Whether DirectWrite has to shape 直 in `font`, as where it looks different by the
/// language: a font with such shapes has them for this one, the best known of those.
/// To go through the features of a font takes much longer.
fn is_shaped(font: &IDWriteFont) -> Result<bool> {
    if !font_has_char(font, '直'.into()) {
        return Ok(false);
    }
    let (mut simple, mut length) = (BOOL(0), 0);
    // SAFETY: COM calls on live objects, with local out values.
    unsafe {
        let face = font.CreateFontFace()?;
        let analyzer = crate::gfx::dwrite().CreateTextAnalyzer()?;
        let analyzer: IDWriteTextAnalyzer1 = analyzer.cast()?;
        analyzer.GetTextComplexity(w!("直"), 1, &face, &mut simple, &mut length, None)?;
    }
    Ok(!simple.as_bool())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs(text: &str, app: &str) -> Vec<String> {
        let units: Vec<u16> = text.encode_utf16().collect();
        han_runs(&units, Locale::parse(app), |_| false)
            .into_iter()
            .map(|run| String::from_utf16(&units[run.start as usize..run.end as usize]).unwrap())
            .collect()
    }

    #[test]
    fn han_characters_take_the_users_language_where_the_app_has_none() {
        assert_eq!(runs("A 选，①“直骨”。", "en"), ["选，", "直骨"]);
        assert_eq!(
            runs("佐々木 𠮷 葛\u{E0100}城", "tr"),
            ["佐々木", "𠮷", "葛\u{E0100}城"]
        );
        // The paragraph with kana is Japanese.
        assert_eq!(runs("直骨\n東京タワー\r\n直", "en"), ["直骨", "直"]);
        assert!(runs("½ é, Привет", "en").is_empty());
        for app in ["zh", "zh-Hant-TW", "ja", "ko-KR"] {
            assert!(runs("选", app).is_empty(), "{app}");
        }
    }
}
