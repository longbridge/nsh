//! Dictionary words in Chinese and Japanese for `nsh_core::words`. Use
//! Windows' ICU, warming its dictionary off the window thread on the first
//! press on an ideograph or kana.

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
            let (dll, legacy) = [(w!("icu.dll"), false), (w!("icuuc.dll"), true)]
                .into_iter()
                .find_map(|(name, legacy)| {
                    LoadLibraryExW(name, None, LOAD_LIBRARY_SEARCH_SYSTEM32)
                        .ok()
                        .map(|dll| (dll, legacy))
                })?;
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

pub(crate) fn prepare(text: &nsh_core::AttributedText, hit: impl FnOnce() -> Option<u32>) {
    // Equal byte and UTF-16 lengths mean ASCII. Skip even the hit test.
    if START.is_completed() || text.text.len() == text.len_utf16() as usize {
        return;
    }
    if let Some(index) = hit()
        && text.text[utf16_to_byte(&text.text, index)..]
            .chars()
            .next()
            .is_some_and(nsh_core::words::is_spaceless)
    {
        start();
    }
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
