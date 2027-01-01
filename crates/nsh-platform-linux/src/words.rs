//! Dictionary words in Chinese and Japanese for `nsh_core::words`, from the
//! system's ICU, opened with `dlopen` where it is installed: nothing of it is
//! needed to build or to start an app. Pango's own word boundaries use no
//! dictionary.
//!
//! After the first press in text with an ideograph or kana ([`prepare`]), a
//! thread of its own opens it and reads its dictionary. Until that is done, and
//! without ICU, there is no word here and each caller keeps its own rule.

use std::{
    cell::{OnceCell, RefCell},
    ffi::{CString, c_char, c_int, c_void},
    ops::Range,
    ptr::NonNull,
    rc::{self, Rc},
    sync::{Arc, Mutex, Once, OnceLock, Weak},
    time::Duration,
};

use gtk4::glib;
use nsh_core::{
    AttributedText, NodeId,
    text_edit::{byte_to_utf16, utf16_to_byte},
};

use crate::{surface::Surface, text::LinuxLayout};

type Open = unsafe extern "C" fn(c_int, *const c_char, *const u16, i32, *mut c_int) -> *mut c_void;
type SetText = unsafe extern "C" fn(*mut c_void, *const u16, i32, *mut c_int);
type Following = unsafe extern "C" fn(*mut c_void, i32) -> i32;
type Previous = unsafe extern "C" fn(*mut c_void) -> i32;
type Close = unsafe extern "C" fn(*mut c_void);

struct Icu {
    open: Open,
    set_text: SetText,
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
                set_text: std::mem::transmute::<*mut c_void, SetText>(symbol("ubrk_setText")?),
                following: std::mem::transmute::<*mut c_void, Following>(symbol("ubrk_following")?),
                previous: std::mem::transmute::<*mut c_void, Previous>(symbol("ubrk_previous")?),
                close: std::mem::transmute::<*mut c_void, Close>(symbol("ubrk_close")?),
            })
        }
    }

    fn iterator(&'static self) -> Option<WordIterator> {
        const UBRK_WORD: c_int = 1;
        let mut status = 0;
        // SAFETY: ICU takes a null text, which `word` sets before any use.
        // The root locale: the dictionary is the same in every locale, while
        // the process's may bring word rules of its own (POSIX).
        let raw = unsafe { (self.open)(UBRK_WORD, c"".as_ptr(), std::ptr::null(), 0, &mut status) };
        Some(WordIterator {
            icu: self,
            raw: NonNull::new(raw)?,
            units: Vec::new(),
        })
    }
}

/// An ICU word iterator kept for the next lookup: opening one takes most of
/// the time of a lookup.
struct WordIterator {
    icu: &'static Icu,
    raw: NonNull<c_void>,
    /// The text `raw` reads, which ICU does not copy. Empty when it has none.
    units: Vec<u16>,
}

// SAFETY: ICU lets one thread at a time use an iterator, whichever it is, and
// `raw` and the buffer it reads move together.
unsafe impl Send for WordIterator {}

impl Drop for WordIterator {
    fn drop(&mut self) {
        // SAFETY: opened by `Icu::iterator`, and closed only here.
        unsafe { (self.icu.close)(self.raw.as_ptr()) };
    }
}

impl WordIterator {
    fn word(&mut self, text: &str, at: usize) -> Option<Range<usize>> {
        // ICU keeps the words it found in a text until it is given another,
        // and a drag asks for the same text at every move.
        if !text.encode_utf16().eq(self.units.iter().copied()) {
            self.units.clear();
            self.units.extend(text.encode_utf16());
            let mut status = 0;
            // SAFETY: `units` stays as it is until the next call here.
            unsafe {
                (self.icu.set_text)(
                    self.raw.as_ptr(),
                    self.units.as_ptr(),
                    self.units.len() as i32,
                    &mut status,
                );
            }
            if status > 0 {
                self.units.clear();
                return None;
            }
        }
        let offset = byte_to_utf16(text, at) as i32;
        // SAFETY: the iterator reads `units`, set above or by an earlier call.
        let (start, end) = unsafe {
            // Following moves strictly past the pressed character, even at
            // the start of a word. Previous then finds that word's start.
            let end = (self.icu.following)(self.raw.as_ptr(), offset);
            let start = (self.icu.previous)(self.raw.as_ptr());
            (start, end)
        };
        if start < 0 || end <= offset {
            return None;
        }
        Some(utf16_to_byte(text, start as u32)..utf16_to_byte(text, end as u32))
    }
}

static START: Once = Once::new();
static ICU: OnceLock<Option<&'static Icu>> = OnceLock::new();
/// The iterator the worker read the dictionary with, for the first thread
/// that looks up a word.
static WARM: Mutex<Option<WordIterator>> = Mutex::new(None);

/// The most bytes [`prepare`] checks during the press.
const SHORT: usize = 256;

thread_local! {
    static ITERATOR: RefCell<Option<WordIterator>> = const { RefCell::new(None) };
    /// The press in a long text [`prepare`] queued last.
    static QUEUED: RefCell<Option<Pressed>> = const { RefCell::new(None) };
    static CHECK: OnceCell<glib::Source> = const { OnceCell::new() };
}

/// A press to look at once the main loop is idle. Holds only what costs the
/// press nothing to keep: finding the view and the character waits.
struct Pressed {
    surface: rc::Weak<Surface>,
    view: NodeId,
    /// A `Weak` also keeps the address from being given to another text.
    text: Weak<AttributedText>,
    /// In the window's coordinates.
    point: (f32, f32),
}

impl Pressed {
    /// Loads the dictionary if the text, when it is still there, has Chinese
    /// or Japanese.
    fn check(&self) {
        if START.is_completed() {
            return;
        }
        if let Some(text) = self.text.upgrade()
            && contains_spaceless(&text.text)
        {
            let at = self.offset(&text).unwrap_or(0);
            start_for(Some((text, at)));
        }
    }

    /// The byte offset in `text` of the caret position nearest the press,
    /// while the view still shows that text.
    fn offset(&self, text: &Arc<AttributedText>) -> Option<usize> {
        let surface = self.surface.upgrade()?;
        let view = surface
            .mounter
            .try_borrow()
            .ok()?
            .views
            .get(&self.view)?
            .clone();
        let (x, y) = crate::input::local(&surface, &view, self.point.0, self.point.1);
        let state = view.try_state().ok()?;
        let drawn = state.text.as_ref()?;
        if !Arc::ptr_eq(&drawn.text, text) {
            return None;
        }
        let origin = drawn.content.origin;
        let hit = drawn
            .layout
            .downcast::<LinuxLayout>()?
            .hit_test(x - origin.x.0, y - origin.y.0);
        Some(utf16_to_byte(&text.text, hit.offset))
    }
}

/// A press in `text`, which a double click may follow: loads the dictionary
/// in the background when the text has Chinese or Japanese. The whole text
/// counts, not the character at `point`, which would take a second hit test.
pub(crate) fn prepare(
    surface: &Rc<Surface>,
    view: NodeId,
    text: &Arc<AttributedText>,
    point: (f32, f32),
) {
    // Equal byte and UTF-16 lengths mean ASCII.
    if START.is_completed() || text.text.len() == text.len_utf16() as usize {
        return;
    }
    let pressed = || Pressed {
        surface: Rc::downgrade(surface),
        view,
        text: Arc::downgrade(text),
        point,
    };
    // In an app without Chinese or Japanese the check never ends in a start,
    // so every press would pay for it. A short text takes less time to check
    // than to queue; a long one is checked once, after its first press.
    if text.text.len() <= SHORT {
        if !contains_spaceless(&text.text) {
            return;
        }
        // Once in an app, so a source to keep would not pay.
        let pressed = pressed();
        glib::idle_add_local_once(move || pressed.check());
        return;
    }
    if QUEUED.with_borrow(|queued| {
        queued
            .as_ref()
            .is_some_and(|p| std::ptr::eq(p.text.as_ptr(), Arc::as_ptr(text)))
    }) {
        return;
    }
    QUEUED.set(Some(pressed()));
    CHECK.with(|check| {
        let source = check.get_or_init(check_source);
        // SAFETY: a source this thread keeps.
        unsafe { glib::ffi::g_source_set_ready_time(source.as_ptr(), 0) };
    });
}

/// The source that checks the press of `QUEUED` once the main loop is idle.
/// Kept, as waking one costs a press less than adding one. It is a timeout
/// because an idle source is always ready.
fn check_source() -> glib::Source {
    let never = Duration::from_millis(u32::MAX.into());
    let source = glib::timeout_source_new(
        never,
        Some("nsh-words"),
        glib::Priority::DEFAULT_IDLE,
        || {
            if START.is_completed() {
                return glib::ControlFlow::Break;
            }
            QUEUED.with_borrow(|queued| {
                if let Some(pressed) = queued {
                    pressed.check();
                }
            });
            glib::ControlFlow::Continue
        },
    );
    source.attach(None);
    source
}

/// Whether `text` has a character of `nsh_core::words::is_spaceless`. Looks
/// for the UTF-8 lead bytes of its ranges in blocks the compiler can
/// vectorise, and decodes only the candidates.
fn contains_spaceless(text: &str) -> bool {
    const BLOCK: usize = 64;
    // F0 9F leads emoji, F0 A0 and on the ideographs.
    let candidate =
        |(b, next): (&u8, &u8)| matches!(b, 0xE3..=0xE9 | 0xEF) | ((*b == 0xF0) & (*next != 0x9F));
    let bytes = text.as_bytes();
    // The last byte has no next one, and is never a lead byte of these.
    let nexts = bytes.get(1..).unwrap_or_default();
    bytes
        .chunks(BLOCK)
        .zip(nexts.chunks(BLOCK))
        .enumerate()
        .any(|(k, (block, nexts))| {
            let pairs = || block.iter().zip(nexts);
            pairs().fold(false, |any, pair| any | candidate(pair))
                && pairs().enumerate().any(|(i, pair)| {
                    candidate(pair)
                        && text[k * BLOCK + i..]
                            .chars()
                            .next()
                            .is_some_and(nsh_core::words::is_spaceless)
                })
        })
}

pub(crate) fn start() {
    start_for(None);
}

/// The character whose word a double click at the caret position `at` of
/// `text` asks for: the one after it, or else the one before. Where neither
/// is Chinese or Japanese, the first of `text` that is.
fn spaceless_near(text: &str, at: usize) -> Option<usize> {
    let (before, after) = text.split_at_checked(at)?;
    let next = after.chars().next().map(|c| (at, c));
    let all = text.char_indices();
    next.into_iter()
        .chain(before.char_indices().next_back())
        .chain(all)
        .find(|&(_, c)| nsh_core::words::is_spaceless(c))
        .map(|(at, _)| at)
}

/// Loads the dictionary, then looks up the word at the byte offset `pressed`
/// names in its text while the main thread is idle, so that a double click
/// there finds everything ready.
fn start_for(pressed: Option<(Arc<AttributedText>, usize)>) {
    START.call_once(|| {
        let worker = std::thread::Builder::new()
            .name("nsh-words".into())
            .spawn(move || {
                // Never dropped, as the library is never closed.
                let icu: Option<&'static Icu> = Icu::load().map(|icu| &*Box::leak(Box::new(icu)));
                match icu {
                    // The first lookup, not opening the library, reads the
                    // dictionary. `ICU` is set after it, so that no other
                    // thread reads it instead.
                    Some(icu) => {
                        if let Some(mut iterator) = icu.iterator() {
                            iterator.word("中文", 0);
                            *WARM.lock().unwrap() = Some(iterator);
                        }
                    }
                    None => log::debug!("no system ICU: no dictionary words in Chinese, Japanese"),
                }
                let _ = ICU.set(icu);
                if let (Some(_), Some((text, at))) = (icu, pressed) {
                    glib::idle_add_once(move || {
                        if let Some(at) = spaceless_near(&text.text, at) {
                            nsh_core::words::spaceless_word_at(&text.text, at);
                        }
                    });
                }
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
    let icu = (*ICU.get()?)?;
    ITERATOR.with_borrow_mut(|kept| {
        if kept.is_none() {
            *kept = WARM.lock().unwrap().take().or_else(|| icu.iterator());
        }
        kept.as_mut()?.word(text, at)
    })
}

#[cfg(test)]
pub(crate) fn is_started() -> bool {
    START.is_completed()
}

/// Waits for the dictionary, which something before this began to load.
#[cfg(test)]
pub(crate) fn wait_for_dictionary() {
    assert!(is_started(), "nothing began to load the dictionary");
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
        // The kept iterator answers for the text it is given, not an earlier
        // one, and again for the same text.
        assert_eq!(word("选择这一句话", "择"), "选择");
        assert_eq!(word("选择这一句话", "句"), "一句");
        assert_eq!(word("选择这一句话", "选"), "选择");
        // A thread of its own has an iterator of its own.
        let other = std::thread::spawn(|| word_at("我喜欢北京天安门", 9));
        assert_eq!(other.join().unwrap(), Some(9..15));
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
    fn the_check_agrees_with_core_on_every_character() {
        let mut buffer = [0; 4];
        for c in '\0'..=char::MAX {
            assert_eq!(
                contains_spaceless(c.encode_utf8(&mut buffer)),
                nsh_core::words::is_spaceless(c),
                "{c:?}"
            );
        }
        // Across the edge of a block, and after a candidate that is none.
        for before in 56..=72 {
            let pad = "a".repeat(before);
            for (c, spaceless) in [("择", true), ("𠀀", true), ("😀", false), ("，", false)] {
                assert_eq!(contains_spaceless(&format!("{pad}{c}")), spaceless);
                assert_eq!(contains_spaceless(&format!("{pad}{c}b")), spaceless);
                assert!(contains_spaceless(&format!("，{pad}{c}择")));
            }
        }
    }

    #[test]
    fn the_word_looked_up_is_the_pressed_one() {
        let text = "ab 选择，北京";
        let at = |s: &str| text.find(s).unwrap();
        assert_eq!(spaceless_near(text, at("择")), Some(at("择")));
        assert_eq!(spaceless_near(text, at("北")), Some(at("北")));
        // Before the comma, and at the end: the character before.
        assert_eq!(spaceless_near(text, at("，")), Some(at("择")));
        assert_eq!(spaceless_near(text, text.len()), Some(at("京")));
        // Not at the press: the first one.
        assert_eq!(spaceless_near(text, 1), Some(at("选")));
        assert_eq!(spaceless_near("ab", 1), None);
        // Inside a character, or past the end.
        assert_eq!(spaceless_near("选", 1), None);
        assert_eq!(spaceless_near("选", 9), None);
    }

    #[test]
    fn a_version_not_installed_is_passed_over() {
        assert!(Icu::load_version(1).is_none());
    }
}
