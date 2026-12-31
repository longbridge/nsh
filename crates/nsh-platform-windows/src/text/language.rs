//! The language DirectWrite takes a text's fonts by.
//!
//! DirectWrite has fonts for Han characters by the full name of a Chinese
//! language, Japanese and Korean. By any other it takes what it finds from a
//! Japanese font and the rest from a Taiwanese one, so a line of Chinese in an
//! English app was set in both. There the Han characters the app's own fonts
//! lack are given the user's language, and everything else keeps the app's.

use nsh_core::platform::Locale;
use windows::{Win32::Graphics::DirectWrite::IDWriteTextLayout, core::HSTRING};

use super::{ResolvedFamily, range};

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

/// The Han characters of `text` that take the fonts of the user's language
/// ([`crate::system::han_language`]) in an app of `locale`, in runs; none when
/// that has fonts for them, or is not known, as in a canvas. A paragraph with
/// kana is Japanese and has none either: DirectWrite sets it in a Japanese
/// font in any app. Nor has a character of which `own` says that a font the app
/// names has it: some fonts draw it by the language, and there that is the app's.
pub(crate) fn han_runs(
    text: &[u16],
    locale: Option<Locale>,
    mut own: impl FnMut(u32, char) -> bool,
) -> Vec<(u32, u32)> {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    // Most texts have nothing from there on. The compiler vectorizes `max`, not `all`.
    if locale.is_none_or(has_han_fonts) || text.iter().copied().max() < Some(0x3000) {
        return runs;
    }
    let mut at = 0;
    for paragraph in text.split_inclusive(|unit| matches!(unit, 0x0A | 0x0D | 0x2029)) {
        let end = at + paragraph.len() as u32;
        if !paragraph.iter().any(|&unit| is_kana(unit)) {
            for c in char::decode_utf16(paragraph.iter().copied()) {
                let c = c.unwrap_or(char::REPLACEMENT_CHARACTER);
                let next = at + c.len_utf16() as u32;
                let falls_back = is_han(c) && !own(at, c);
                match runs.last_mut() {
                    // One font has a character with its variation selector.
                    Some(last) if last.1 == at && (falls_back || is_selector(c)) => last.1 = next,
                    _ if falls_back => runs.push((at, next)),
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

/// Gives the Han characters of `layout`'s `text` the user's language
/// ([`han_runs`]); its format has the app's, `locale`, and the fonts of `family`.
pub(crate) fn set_han_language(
    layout: &IDWriteTextLayout,
    text: &[u16],
    locale: Option<Locale>,
    family: impl FnOnce() -> ResolvedFamily,
) {
    let family = std::cell::LazyCell::new(family);
    set_language_of(layout, han_runs(text, locale, |_, c| family.has_han(c)));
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
        // The app's own fonts have the one character.
        han_runs(&units, Locale::parse(app), |_, c| c == '自')
            .into_iter()
            .map(|(start, end)| String::from_utf16(&units[start as usize..end as usize]).unwrap())
            .collect()
    }

    #[test]
    fn han_characters_take_the_users_language_where_the_app_has_none() {
        assert_eq!(runs("A 选，①“直骨”。", "en"), ["选，", "直骨"]);
        assert_eq!(runs("选自直", "en"), ["选", "直"]);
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
