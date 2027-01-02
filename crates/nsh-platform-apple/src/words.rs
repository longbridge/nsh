//! Words in Chinese and Japanese text as the system's text views find them
//! (`CFStringTokenizer`, with its dictionaries), for `nsh_core::words`.

use std::{cell::RefCell, ffi::c_void, ops::Range, ptr::NonNull};

use nsh_core::text_edit::utf16_len;
use objc2_core_foundation::{CFRange, CFString};

/// `kCFStringTokenizerUnitWord`.
const UNIT_WORD: usize = 0;
/// `kCFStringTokenizerTokenNone`.
const TOKEN_NONE: usize = 0;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringTokenizerCreate(
        allocator: *const c_void,
        string: *const CFString,
        range: CFRange,
        options: usize,
        locale: *const c_void,
    ) -> *mut c_void;
    fn CFStringTokenizerSetString(tokenizer: *mut c_void, string: *const CFString, range: CFRange);
    fn CFStringTokenizerGoToTokenAtIndex(tokenizer: *mut c_void, index: isize) -> usize;
    fn CFStringTokenizerGetCurrentTokenRange(tokenizer: *mut c_void) -> CFRange;
    fn CFRelease(object: *const c_void);
}

/// Installs the segmenter (once per process).
pub fn install() {
    nsh_core::words::install(word_at);
}

/// The tokenizer and the text it holds, kept for the next word. Making one
/// takes about 2 ms, and giving it a text finds all of that text's words; the
/// word keys, which ask at every repeat, mostly ask about the same text.
struct Kept {
    tokenizer: NonNull<c_void>,
    text: String,
}

impl Drop for Kept {
    fn drop(&mut self) {
        // SAFETY: made by `CFStringTokenizerCreate`, which this owns.
        unsafe { CFRelease(self.tokenizer.as_ptr()) };
    }
}

impl Kept {
    fn new(text: &str) -> Option<Self> {
        let all = CFRange::new(0, utf16_len(text) as isize);
        // SAFETY: the tokenizer retains the string, and `all` is its range.
        let tokenizer = NonNull::new(unsafe {
            CFStringTokenizerCreate(
                std::ptr::null(),
                &*CFString::from_str(text),
                all,
                UNIT_WORD,
                // The current locale's rules; Chinese and Japanese words are
                // found in any.
                std::ptr::null(),
            )
        })?;
        Some(Self {
            tokenizer,
            text: text.to_owned(),
        })
    }

    fn set(&mut self, text: &str) {
        if self.text == text {
            return;
        }
        self.text.clear();
        self.text.push_str(text);
        let all = CFRange::new(0, utf16_len(text) as isize);
        // SAFETY: as in `new`.
        unsafe {
            CFStringTokenizerSetString(self.tokenizer.as_ptr(), &*CFString::from_str(text), all);
        }
    }
}

thread_local! {
    static KEPT: RefCell<Option<Kept>> = const { RefCell::new(None) };
}

/// The byte range of the word that holds the character at byte `at` of
/// `text`.
fn word_at(text: &str, at: usize) -> Option<Range<usize>> {
    KEPT.with_borrow_mut(|kept| {
        match kept {
            Some(kept) => kept.set(text),
            None => *kept = Some(Kept::new(text)?),
        }
        let tokenizer = kept.as_ref()?.tokenizer.as_ptr();
        let index = utf16_len(&text[..at]);
        // SAFETY: the tokenizer is alive, and `index` is in its text.
        let word = unsafe {
            if CFStringTokenizerGoToTokenAtIndex(tokenizer, index as isize) == TOKEN_NONE {
                return None;
            }
            CFStringTokenizerGetCurrentTokenRange(tokenizer)
        };
        let start = usize::try_from(word.location).ok()?;
        let end = start + usize::try_from(word.length).ok()?;
        let before = text[..at].chars().rev();
        let after = text[at..].chars();
        Some(
            at - bytes_of(before, index.checked_sub(start)?)?
                ..at + bytes_of(after, end.checked_sub(index)?)?,
        )
    })
}

/// The bytes of the next `units` UTF-16 units of `chars` (`None` when they end
/// inside a surrogate pair or past the last one).
fn bytes_of(mut chars: impl Iterator<Item = char>, mut units: usize) -> Option<usize> {
    let mut bytes = 0;
    while units > 0 {
        let c = chars.next()?;
        units = units.checked_sub(c.len_utf16())?;
        bytes += c.len_utf8();
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chinese_and_japanese_words() {
        fn word<'a>(text: &'a str, ch: &str) -> Option<&'a str> {
            let at = text.find(ch).unwrap();
            word_at(text, at).map(|r| &text[r])
        }
        assert_eq!(word("选择这一句话", "择"), Some("选择"));
        assert_eq!(word("我喜欢北京天安门", "安"), Some("天安门"));
        assert_eq!(word("今日は良い天気ですね", "良"), Some("良い"));
        // The kept tokenizer answers for the text it is given, not an earlier
        // one, and for any place in a text it has.
        let text = "选择这一句话";
        for (at, found) in [(3, 0..6), (6, 6..9), (0, 0..6), (15, 15..18)] {
            assert_eq!(word_at(text, at), Some(found));
        }
    }

    #[test]
    fn offsets_past_astral_characters() {
        // 𠀀 is two UTF-16 units and four bytes.
        let text = "𠀀选择";
        let at = text.find('择').unwrap();
        let range = word_at(text, at).unwrap();
        assert!(range.contains(&at));
        assert!(text.is_char_boundary(range.start) && text.is_char_boundary(range.end));
    }
}
