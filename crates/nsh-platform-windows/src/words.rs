//! Dictionary words in Chinese and Japanese for `nsh_core::words`. Use
//! Windows' ICU, loading it only on the first such selection.

use std::{ffi::c_void, ops::Range, sync::OnceLock};

use nsh_core::text_edit::{byte_to_utf16, utf16_to_byte};
use windows::{
    Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    core::{s, w},
};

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
                open: std::mem::transmute::<_, Open>(GetProcAddress(dll, s!("ubrk_open"))?),
                following: std::mem::transmute::<_, Following>(GetProcAddress(
                    dll,
                    s!("ubrk_following"),
                )?),
                previous: std::mem::transmute::<_, Previous>(GetProcAddress(
                    dll,
                    s!("ubrk_previous"),
                )?),
                close: std::mem::transmute::<_, Close>(GetProcAddress(dll, s!("ubrk_close"))?),
                legacy,
            })
        }
    }

    fn word(&self, text: &str, at: usize) -> Option<Range<usize>> {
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

pub(crate) fn word_at(text: &str, at: usize) -> Option<Range<usize>> {
    static ICU: OnceLock<Option<Icu>> = OnceLock::new();
    let icu = ICU.get_or_init(Icu::load).as_ref()?;
    // Only the split ICU libraries (Windows 10 before 1903) require COM.
    if icu.legacy {
        crate::system::with_com_mta(|| icu.word(text, at))
    } else {
        icu.word(text, at)
    }
}
