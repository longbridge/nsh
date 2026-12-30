//! Simple case folding for UI Automation and dictionary words in Chinese
//! and Japanese for `nsh_core::words`. Use
//! Windows' ICU, warming its dictionary off the window thread on the first
//! press in text containing an ideograph or kana.

use std::{
    ffi::c_void,
    ops::Range,
    sync::{Once, OnceLock},
};

use nsh_core::text_edit::{byte_to_utf16, utf16_to_byte};
use windows::{
    Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    core::{s, w},
};

type Proc = unsafe extern "system" fn() -> isize;
type Open = unsafe extern "C" fn(i32, *const u8, *const u16, i32, *mut i32) -> *mut c_void;
type Following = unsafe extern "C" fn(*mut c_void, i32) -> i32;
type Previous = unsafe extern "C" fn(*mut c_void) -> i32;
type Close = unsafe extern "C" fn(*mut c_void);

/// Keep the system library loaded for the lifetime of the function pointers.
fn system_icu() -> Option<(windows::Win32::Foundation::HMODULE, bool)> {
    [(w!("icu.dll"), false), (w!("icuuc.dll"), true)]
        .into_iter()
        .find_map(|(name, legacy)| {
            // SAFETY: constant DLL names searched only in the system directory.
            unsafe { LoadLibraryExW(name, None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
                .ok()
                .map(|dll| (dll, legacy))
        })
}

/// Unicode simple case folding maps one scalar to one scalar, including
/// supplementary letters. It does not need the word-break dictionary.
pub(crate) fn with_case_fold<R>(search: impl FnOnce(&dyn Fn(char) -> char) -> R) -> R {
    type Fold = unsafe extern "C" fn(i32, u32) -> i32;
    static FOLD: OnceLock<Option<(Fold, bool)>> = OnceLock::new();
    let Some(&(fold, legacy)) = FOLD
        .get_or_init(|| {
            let (dll, legacy) = system_icu()?;
            // SAFETY: u_foldCase(UChar32, uint32_t) returns UChar32 (icu.h).
            let fold = unsafe {
                std::mem::transmute::<Proc, Fold>(GetProcAddress(dll, s!("u_foldCase"))?)
            };
            Some((fold, legacy))
        })
        .as_ref()
    else {
        return search(&fallback_fold);
    };
    let convert = |c: char| {
        if c.is_ascii() {
            return c.to_ascii_lowercase();
        }
        if caseless(c) {
            return c;
        }
        // SAFETY: a Unicode scalar and U_FOLD_CASE_DEFAULT.
        char::from_u32(unsafe { fold(c as i32, 0) } as u32).unwrap_or(c)
    };
    if legacy {
        crate::system::with_com_mta(|| search(&convert))
    } else {
        search(&convert)
    }
}

/// Chinese, Japanese and what comes after the last script with cases, emoji
/// among it: most of a text that has them needs no call into ICU.
fn caseless(c: char) -> bool {
    matches!(c, '\u{2E80}'..'\u{A640}' | '\u{1F000}'..)
}

fn fallback_fold(c: char) -> char {
    // Without ICU keep single-scalar lowercase mappings. Never take just
    // the first letter of a multi-character mapping such as dotted I.
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some('ς'), None) => 'σ',
        (Some(one), None) => one,
        _ => c,
    }
}

struct Icu {
    open: Open,
    following: Following,
    previous: Previous,
    close: Close,
    legacy: bool,
}

impl Icu {
    fn load() -> Option<Self> {
        // SAFETY: only the system ICU, kept loaded for the lifetime of the
        // function pointers. Their signatures are ICU's C API in icu.h.
        unsafe {
            let (dll, legacy) = system_icu()?;
            Some(Self {
                open: std::mem::transmute::<Proc, Open>(GetProcAddress(dll, s!("ubrk_open"))?),
                following: std::mem::transmute::<Proc, Following>(GetProcAddress(
                    dll,
                    s!("ubrk_following"),
                )?),
                previous: std::mem::transmute::<Proc, Previous>(GetProcAddress(
                    dll,
                    s!("ubrk_previous"),
                )?),
                close: std::mem::transmute::<Proc, Close>(GetProcAddress(dll, s!("ubrk_close"))?),
                legacy,
            })
        }
    }

    fn word(&self, text: &str, at: usize) -> Option<Range<usize>> {
        // Only the split ICU libraries (Windows 10 before 1903) require COM.
        if self.legacy {
            crate::system::with_com_mta(|| self.lookup(text, at))
        } else {
            self.lookup(text, at)
        }
    }

    fn lookup(&self, text: &str, at: usize) -> Option<Range<usize>> {
        const UBRK_WORD: i32 = 1;
        let units: Vec<u16> = text.encode_utf16().collect();
        let offset = byte_to_utf16(text, at) as i32;
        let mut status = 0;
        // SAFETY: core gives us at most 129 characters. The UTF-16 buffer
        // lives through close. A null locale selects the system default.
        let (start, end) = unsafe {
            let it = (self.open)(
                UBRK_WORD,
                std::ptr::null(),
                units.as_ptr(),
                units.len() as i32,
                &mut status,
            );
            if it.is_null() {
                return None;
            }
            // Following moves strictly past the pressed character, even at
            // the start of a word. Previous then finds that word's start.
            let end = (self.following)(it, offset);
            let start = (self.previous)(it);
            (self.close)(it);
            (start, end)
        };
        if start < 0 || end <= offset {
            return None;
        }
        Some(utf16_to_byte(text, start as u32)..utf16_to_byte(text, end as u32))
    }
}

static START: Once = Once::new();
static ICU: OnceLock<Option<Icu>> = OnceLock::new();

pub(crate) fn prepare(text: &nsh_core::AttributedText) {
    // Equal byte and UTF-16 lengths mean ASCII. Skip even the byte scan.
    if START.is_completed() || text.text.len() == text.len_utf16() as usize {
        return;
    }
    if contains_spaceless(&text.text) {
        start();
    }
}

// Check the text rather than hit-testing the press a second time. Test
// both UTF-8 lead byte ranges without branching so the scan vectorizes.
fn contains_spaceless(text: &str) -> bool {
    let candidate = text.as_bytes().chunks(64).any(|block| {
        block.iter().fold(false, |any, b| {
            any | matches!(b, 0xE3..=0xE9) | (*b >= 0xEF)
        })
    });
    candidate && text.chars().any(nsh_core::words::is_spaceless)
}

fn start() {
    START.call_once(|| {
        let worker = std::thread::Builder::new()
            .name("nsh-words".into())
            .spawn(|| {
                let icu = Icu::load();
                if let Some(icu) = &icu {
                    // The first lookup, not loading the DLL, reads the dictionary.
                    icu.word("中文", 0);
                }
                let _ = ICU.set(icu);
            });
        if let Err(e) = worker {
            log::warn!("cannot load the word dictionary: {e}");
            let _ = ICU.set(None);
        }
    });
}

pub(crate) fn word_at(text: &str, at: usize) -> Option<Range<usize>> {
    // A lookup without a preceding press can also start the worker. Never
    // wait for it: until it finishes the caller keeps its selection rule.
    start();
    ICU.get()?.as_ref()?.word(text, at)
}

#[cfg(test)]
pub(crate) fn wait_for_dictionary() {
    assert!(START.is_completed());
    assert!(ICU.wait().is_some());
}

#[cfg(test)]
mod tests {
    use super::{caseless, contains_spaceless, fallback_fold};

    #[test]
    fn fallback_keeps_single_scalar_mappings() {
        assert_eq!(fallback_fold('𐐀'), '𐐨');
        assert_eq!(fallback_fold('Σ'), fallback_fold('ς'));
        assert_ne!(fallback_fold('İ'), fallback_fold('i'));
    }

    #[test]
    fn letters_taken_for_caseless_are() {
        for c in ('\0'..=char::MAX).filter(|&c| caseless(c)) {
            assert!(
                c.to_lowercase().eq([c]) && c.to_uppercase().eq([c]),
                "{c:?}"
            );
        }
    }

    #[test]
    fn only_text_with_ideographs_or_kana_needs_the_dictionary() {
        for text in ["English", "français", "Grüße", "한글", "hello 😀", "。"] {
            assert!(!contains_spaceless(text), "{text}");
        }
        for text in ["中文", "かな", "ｶﾅ", "𠀀", "한글 漢字"] {
            assert!(contains_spaceless(text), "{text}");
        }
        assert!(contains_spaceless(&format!("{}择", "a".repeat(64))));
    }
}
