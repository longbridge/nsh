//! Dictionary words in Chinese and Japanese for `nsh_core::words`, from the
//! system's ICU, opened with `dlopen` where it is installed: nothing of it is
//! needed to build or to start an app. Pango's own word boundaries use no
//! dictionary.
//!
//! The first press in text with an ideograph or kana ([`prepare`]) opens it
//! and reads its dictionary on a thread of its own. Until that is done, and
//! without ICU, there is no word here and each caller keeps its own rule.

use std::{
    ffi::{CString, c_char, c_int, c_void},
    ops::Range,
    sync::{Once, OnceLock},
};

use nsh_core::text_edit::{byte_to_utf16, utf16_to_byte};

type Open = unsafe extern "C" fn(c_int, *const c_char, *const u16, i32, *mut c_int) -> *mut c_void;
type Following = unsafe extern "C" fn(*mut c_void, i32) -> i32;
type Previous = unsafe extern "C" fn(*mut c_void) -> i32;
type Close = unsafe extern "C" fn(*mut c_void);

struct Icu {
    open: Open,
    following: Following,
    previous: Previous,
    close: Close,
}

impl Icu {
    fn load() -> Option<Self> {
        // Runtime packages ship libicuuc.so.N and ubrk_open_N. Try the
        // versions on current GTK distributions before probing future ones.
        (70..=80).rev().chain(81..=120).find_map(Self::load_version)
    }

    fn load_version(version: u32) -> Option<Self> {
        let soname = CString::new(format!("libicuuc.so.{version}")).ok()?;
        // SAFETY: a plain dlopen. The library is never closed, so the
        // functions taken from it stay valid for the process.
        let library = unsafe { libc::dlopen(soname.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if library.is_null() {
            return None;
        }
        let symbol = |name: &str| {
            let name = CString::new(format!("{name}_{version}")).ok()?;
            // SAFETY: a library just opened and a NUL-terminated name.
            let symbol = unsafe { libc::dlsym(library, name.as_ptr()) };
            (!symbol.is_null()).then_some(symbol)
        };
        // SAFETY: the signatures are those of ICU's C API (ubrk.h), whose
        // UBreakIteratorType and UErrorCode are C ints.
        unsafe {
            Some(Self {
                open: std::mem::transmute::<*mut c_void, Open>(symbol("ubrk_open")?),
                following: std::mem::transmute::<*mut c_void, Following>(symbol("ubrk_following")?),
                previous: std::mem::transmute::<*mut c_void, Previous>(symbol("ubrk_previous")?),
                close: std::mem::transmute::<*mut c_void, Close>(symbol("ubrk_close")?),
            })
        }
    }

    fn word(&self, text: &str, at: usize) -> Option<Range<usize>> {
        const UBRK_WORD: c_int = 1;
        let units: Vec<u16> = text.encode_utf16().collect();
        let offset = byte_to_utf16(text, at) as i32;
        let mut status = 0;
        // SAFETY: the UTF-16 buffer, at most 129 characters from core, lives
        // through close. The iterator is used by this call alone.
        let (start, end) = unsafe {
            // The root locale: the dictionary is the same in every locale,
            // while the process's may bring word rules of its own (POSIX).
            let it = (self.open)(
                UBRK_WORD,
                c"".as_ptr(),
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

/// A press in `text`, which a double click may follow: loads the dictionary
/// in the background when the text has Chinese or Japanese. The whole text
/// counts, not the character pressed, which would take a second hit test.
pub(crate) fn prepare(text: &nsh_core::AttributedText) {
    // Equal byte and UTF-16 lengths mean ASCII.
    if START.is_completed() || text.text.len() == text.len_utf16() as usize {
        return;
    }
    if contains_spaceless(&text.text) {
        start();
    }
}

// As on Windows, rule out Latin and Hangul by UTF-8 lead byte in blocks
// the compiler can vectorise, then check candidates against core's ranges.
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
                match &icu {
                    // The first lookup, not opening the library, reads the
                    // dictionary.
                    Some(icu) => {
                        icu.word("中文", 0);
                    }
                    None => log::debug!("no system ICU: no dictionary words in Chinese, Japanese"),
                }
                let _ = ICU.set(icu);
            });
        if let Err(e) = worker {
            log::warn!("cannot load the word dictionary: {e}");
            let _ = ICU.set(None);
        }
    });
}

/// The segmenter `nsh_core::words` calls, on the main thread and the
/// engine's. It never waits for the dictionary.
pub(crate) fn word_at(text: &str, at: usize) -> Option<Range<usize>> {
    // A double click may come without a press `prepare` saw.
    start();
    ICU.get()?.as_ref()?.word(text, at)
}

/// Waits for the dictionary a press before this began to load.
#[cfg(test)]
pub(crate) fn wait_for_dictionary() {
    assert!(START.is_completed(), "nothing began to load the dictionary");
    assert!(
        ICU.wait().is_some(),
        "this test needs the system's ICU (libicuuc.so.N) on the library path"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_come_back_in_utf8_offsets() {
        start();
        wait_for_dictionary();
        let word = |text: &str, pressed: &str| {
            let range = word_at(text, text.find(pressed).unwrap()).unwrap();
            text[range].to_owned()
        };
        assert_eq!(word("选择这一句话", "选"), "选择");
        assert_eq!(word("选择这一句话", "择"), "选择");
        // Two UTF-16 units and four bytes before the word.
        assert_eq!(word("𠀀选择这一句话", "择"), "选择");
        assert_eq!(word("今日は良い天気ですね", "良"), "良い");
        assert_eq!(word("今日は良い天気ですね", "い"), "良い");
        // The last word ends with the text.
        assert_eq!(word("我喜欢北京天安门", "门"), "天安门");
    }

    #[test]
    fn only_ideographs_and_kana_start_the_worker() {
        for text in ["English", "français", "한글", "hello 😀", "。"] {
            assert!(!contains_spaceless(text), "{text}");
        }
        for text in ["中文", "かな", "ｶﾅ", "𠀀", "한글 漢字"] {
            assert!(contains_spaceless(text), "{text}");
        }
    }

    #[test]
    fn a_version_not_installed_is_passed_over() {
        assert!(Icu::load_version(1).is_none());
    }
}
