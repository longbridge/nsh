//! The language DirectWrite takes a text's fonts by.
//!
//! DirectWrite has fonts for Han characters by the full name of a Chinese
//! language, Japanese and Korean. By any other it takes what it finds from a
//! Japanese font and the rest from a Taiwanese one, so a line of Chinese in an
//! English app was set in both. There the Han characters the app's own fonts
//! lack are given the user's language ([`han_runs`]).

use std::cell::{Cell, LazyCell, OnceCell};

use nsh_core::platform::Locale;
use skrifa::{
    Tag,
    raw::{FontData, FontRead as _, tables::gsub::Gsub},
};
use windows::{
    Win32::Graphics::DirectWrite::{IDWriteFont, IDWriteFontCollection, IDWriteTextLayout},
    core::{BOOL, HSTRING},
};

use super::{ResolvedFamily, find_matching_font, font_has_char, range};

/// No Han character comes before it.
const FIRST: u16 = 0x3000;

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
/// ([`crate::system::han_language`]) in an app of `locale`, in runs: those of
/// which `takes` says so, by their offset and whether they would go on a run
/// ([`HanFonts::take_users_language`]). None if `kept` says that all are known
/// to keep the app's ([`HanFonts::keep`]).
///
/// There are none when `locale` has fonts for them, or is not known, as in a
/// canvas. A paragraph with kana is Japanese and has none either: DirectWrite
/// sets it in a Japanese font in any app.
pub(crate) fn han_runs(
    text: &[u16],
    locale: Option<Locale>,
    kept: impl FnOnce() -> bool,
    mut takes: impl FnMut(u32, char, bool) -> bool,
) -> Vec<(u32, u32)> {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    // Most texts have nothing from there on. The compiler vectorizes `max`, not `all`.
    if locale.is_none_or(has_han_fonts) || text.iter().copied().max() < Some(FIRST) || kept() {
        return runs;
    }
    let mut at = 0;
    for paragraph in text.split_inclusive(|unit| matches!(unit, 0x0A | 0x0D | 0x2029)) {
        let end = at + paragraph.len() as u32;
        if paragraph.iter().map(|&unit| is_kana(unit)).max() != Some(true) {
            for c in char::decode_utf16(paragraph.iter().copied()) {
                let c = c.unwrap_or(char::REPLACEMENT_CHARACTER);
                let next = at + c.len_utf16() as u32;
                let mut takes = |goes_on| c as u32 >= FIRST.into() && takes(at, c, goes_on);
                match runs.last_mut().filter(|run| run.1 == at) {
                    // One font has a character with its variation selector.
                    Some(run) if is_selector(c) || takes(true) => run.1 = next,
                    None if takes(false) => runs.push((at, next)),
                    _ => {}
                }
                at = next;
            }
        }
        at = end;
    }
    runs
}

/// Whether `unit` is a kana, half-width ones too. Not the marks after them in
/// Unicode, which Chinese names borrow (`・`).
fn is_kana(unit: u16) -> bool {
    matches!(unit, 0x3041..=0x30FA | 0xFF66..=0xFF9F)
}

/// Whether `c` is a Han character, or a full-width form set among them.
///
/// Not the marks of CJK Symbols and Punctuation (`。`, `《`): Japanese and
/// Chinese fonts have them in different widths, and a code editor adds up
/// the widths of characters measured alone. A mark must take the same font
/// alone as in a line.
pub(super) fn is_han(c: char) -> bool {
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

/// The fonts an app names for a text, and what is known of their Han characters.
#[derive(Debug)]
pub(super) struct HanFonts {
    fonts: Vec<IDWriteFont>,
    /// What each character of the first plane is to them, in two bits, once
    /// it was looked at. To ask DirectWrite at every layout made that of a long
    /// text an eighth slower.
    known: Box<[Cell<u64>]>,
    /// Whether one of them draws by the user's language.
    by_language: OnceCell<bool>,
}

impl HanFonts {
    /// A Han character that none of the fonts has.
    const LACKED: u64 = 0b01;
    /// One that a font has. The upper bit says that a character keeps the
    /// app's language, at least alone.
    const OWNED: u64 = 0b10;
    const NO_HAN: u64 = 0b11;

    /// Of the families `primary`, then `others`, each with whether it is
    /// registered, for a text of the weight `face` has, italic or not.
    pub(super) fn new(
        primary: (&HSTRING, bool),
        others: &[(HSTRING, bool)],
        face: (u16, bool),
        system: Option<&IDWriteFontCollection>,
        custom: Option<&IDWriteFontCollection>,
    ) -> Self {
        // DirectWrite takes what the face lacks from the family's regular one.
        const REGULAR: (u16, bool) = (400, false);
        let faces = [Some(face), (face != REGULAR).then_some(REGULAR)];
        let others = others.iter().map(|(name, registered)| (name, *registered));
        let mut fonts = Vec::new();
        for (name, registered) in std::iter::once(primary).chain(others) {
            if let Some(collection) = if registered { custom } else { system } {
                let name = name.to_string_lossy();
                for (weight, italic) in faces.into_iter().flatten() {
                    fonts.extend(find_matching_font(collection, &name, weight, italic));
                }
            }
        }
        Self {
            fonts,
            known: vec![Cell::new(0); 0x1_0000 / 32].into_boxed_slice(),
            by_language: OnceCell::new(),
        }
    }

    /// Whether all characters of `text` are known to keep the app's language.
    pub(super) fn keep(&self, text: &[u16]) -> bool {
        // Without a branch, a long text takes a cycle or two a character.
        text.iter().fold(true, |all, &unit| {
            let known = self.known[usize::from(unit) / 32].get() >> (unit % 32 * 2);
            all & (unit < FIRST || known & Self::OWNED != 0)
        })
    }

    /// Whether `c` is given the user's language: a Han character that the fonts
    /// lack, or one that goes on a run of those, for DirectWrite lays each run
    /// out on its own. Where a font draws by the language, what it has keeps
    /// the app's.
    pub(super) fn take_users_language(&self, c: char, goes_on: bool) -> bool {
        match self.look(c) {
            Self::LACKED => true,
            Self::OWNED => goes_on && !self.draw_by_language(),
            _ => false,
        }
    }

    fn look(&self, c: char) -> u64 {
        let code = u32::from(c);
        let ask = || match c {
            _ if !is_han(c) => Self::NO_HAN,
            _ if self.fonts.iter().any(|font| font_has_char(font, code)) => Self::OWNED,
            _ => Self::LACKED,
        };
        let Some(word) = self.known.get(code as usize / 32) else {
            return ask();
        };
        let shift = code % 32 * 2;
        match word.get() >> shift & 0b11 {
            0 => {
                let found = ask();
                word.set(word.get() | found << shift);
                found
            }
            known => known,
        }
    }

    fn draw_by_language(&self) -> bool {
        *self.by_language.get_or_init(|| {
            let user = crate::system::han_language();
            self.fonts.iter().any(|font| draws_by(user, font))
        })
    }
}

/// Whether `font` has Han characters of `language`'s own.
fn draws_by(language: Locale, font: &IDWriteFont) -> bool {
    let (mut data, mut size) = (std::ptr::null_mut(), 0);
    let (mut context, mut exists) = (std::ptr::null_mut(), BOOL(0));
    // SAFETY: COM calls on a live font with local out values; the table is
    // `size` bytes long and read before its release.
    unsafe {
        let Ok(face) = font.CreateFontFace() else {
            return false;
        };
        let tag = u32::from_le_bytes(*b"GSUB");
        let found = face.TryGetFontTable(tag, &mut data, &mut size, &mut context, &mut exists);
        if found.is_err() || !exists.as_bool() {
            return false;
        }
        let gsub = std::slice::from_raw_parts(data.cast(), size as usize);
        let own = has_han_of(language, gsub) == Some(true);
        face.ReleaseFontTable(context);
        own
    }
}

/// Whether the table `gsub` of a font has Han characters of `language`'s own
/// (`locl`), if it can be read.
fn has_han_of(language: Locale, gsub: &[u8]) -> Option<bool> {
    // Chinese is `ZHS `, `ZHT `, `ZHH ` or `ZHTM`, and a font with any of them
    // counts: which one DirectWrite takes for a locale is not documented, and a
    // yes too many only ends a run at what the font has. No character changes.
    let tag: &[u8] = match language.language() {
        "ja" => b"JAN",
        "ko" => b"KOR",
        _ => b"ZH",
    };
    let gsub = Gsub::read(FontData::new(gsub)).ok()?;
    let (scripts, features) = (gsub.script_list().ok()?, gsub.feature_list().ok()?);
    let script = scripts.select(&[Tag::new(b"hani")])?;
    let script = scripts.get(script.index).ok()?;
    Some(script.lang_sys_records().iter().any(|record| {
        record.lang_sys_tag().as_ref().starts_with(tag)
            && record.lang_sys(script.offset_data()).is_ok_and(|own| {
                own.feature_index_for_tag(&features, Tag::new(b"locl"))
                    .is_some()
            })
    }))
}

/// Gives the Han characters of `layout`'s `text` the user's language
/// ([`han_runs`]); its format has the app's, `locale`, and the fonts of `family`.
pub(crate) fn set_han_language(
    layout: &IDWriteTextLayout,
    text: &[u16],
    locale: Option<Locale>,
    family: impl FnOnce() -> ResolvedFamily,
) {
    let family = LazyCell::new(family);
    let kept = || family.han().keep(text);
    let takes = |_, c, goes_on| family.han().take_users_language(c, goes_on);
    set_language_of(layout, han_runs(text, locale, kept, takes));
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
        // The app's own fonts have two characters, and draw one by the language.
        let takes = |_, c, goes_on| is_han(c) && c != '自' && (c != '有' || goes_on);
        han_runs(&units, Locale::parse(app), || false, takes)
            .into_iter()
            .map(|(start, end)| String::from_utf16(&units[start as usize..end as usize]).unwrap())
            .collect()
    }

    #[test]
    fn han_characters_take_the_users_language_where_the_app_has_none() {
        assert_eq!(runs("A 选，①“直骨”。", "en"), ["选，", "直骨"]);
        assert_eq!(runs("选自直", "en"), ["选", "直"]);
        assert_eq!(runs("有选有。有有", "en"), ["选有"]);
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

    #[test]
    fn a_font_can_have_han_characters_of_the_users_language() {
        let has = |tag: &[u8], user| {
            let gsub: [&[u8]; 7] = [
                // Version 1.0, and where its scripts, features and lookups are.
                b"\0\x01\0\0\0\x0A\0\x24\0\x30",
                b"\0\x01hani\0\x08",
                b"\0\0\0\x01",
                tag,
                b"\0\x0A\0\0\xFF\xFF\0\x01\0\0",
                b"\0\x01locl\0\x08\0\0\0\0",
                b"\0\0",
            ];
            has_han_of(Locale::parse(user).unwrap(), &gsub.concat())
        };
        assert_eq!(has(b"ZHS ", "zh-CN"), Some(true));
        assert_eq!(has(b"ZHT ", "zh-CN"), Some(true));
        assert_eq!(has(b"KOR ", "ko"), Some(true));
        assert_eq!(has(b"JAN ", "zh-CN"), Some(false));
    }
}
