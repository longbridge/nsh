//! The decoder of WOFF and WOFF2 fonts, which [`super::font_data`] runs
//! before a text engine registers one.
//!
//! Native runtimes always have it. A web runtime gets it from a gate of its
//! own (`nsh_feature_woff`, [`set_decoder`]): a runtime published for an
//! app that registers no such font leaves the decoder out, and one that may
//! register one later loads it the first time a font needs it
//! ([`set_requester`]). Fonts that come before it wait in the core
//! ([`crate::Core::register_font`]) and are registered, in order, once the
//! platform answered the request ([`answered`]).

use std::cell::Cell;

/// What decodes a WOFF or WOFF2 file into the TrueType or OpenType data it
/// holds ([`decode`]).
pub type Decode = fn(&[u8]) -> Result<Vec<u8>, String>;

/// The decoder a runtime starts with: native ones link it, a web runtime
/// gets it from its gate.
#[cfg(not(target_arch = "wasm32"))]
const LINKED: Option<Decode> = Some(decode);
#[cfg(target_arch = "wasm32")]
const LINKED: Option<Decode> = None;

thread_local! {
    /// The decoder this runtime has ([`LINKED`], or what [`set_decoder`] set).
    static DECODER: Cell<Option<Decode>> = const { Cell::new(LINKED) };
    /// What asks the platform for the decoder ([`set_requester`]).
    static REQUESTER: Cell<Option<fn()>> = const { Cell::new(None) };
    /// Whether the platform was asked and has not answered yet.
    static REQUESTED: Cell<bool> = const { Cell::new(false) };
}

/// The most a WOFF file's tables may declare they hold: what `wuff` lets a
/// WOFF2 file hold, which it checks itself before it decompresses.
const MAX_WOFF_TABLES: u64 = 128 * 1024 * 1024;

/// Sets the decoder of this runtime's WOFF and WOFF2 fonts ([`decode`]):
/// the web runtime's gate for it does, so that `wuff` and brotli's
/// dictionary are linked only where fonts need them.
pub fn set_decoder(decode: Decode) {
    DECODER.with(|d| d.set(Some(decode)));
}

/// Sets what asks the platform for the decoder the first time a font needs
/// it and this runtime has none. The platform answers with [`answered`],
/// once the decoder is set or did not load.
pub fn set_requester(request: fn()) {
    REQUESTER.with(|r| r.set(Some(request)));
}

/// The platform answered the request for the decoder ([`set_requester`]):
/// [`set_decoder`] ran, or the decoder did not load. Fonts that waited are
/// registered (or refused) by the core's next `fonts_changed`, which the
/// platform calls after this when it returns `true` (a request was
/// waiting for the answer); a font that needs the decoder later asks
/// again.
pub fn answered() -> bool {
    REQUESTED.with(|r| r.replace(false))
}

/// The decoder this runtime has.
pub(crate) fn decoder() -> Option<Decode> {
    DECODER.with(Cell::get)
}

/// Whether `data` is a WOFF or WOFF2 file.
pub(crate) fn is_woff(data: &[u8]) -> bool {
    matches!(data.get(..4), Some(b"wOFF" | b"wOF2"))
}

/// Whether font file `data` must wait for the decoder: a WOFF or WOFF2
/// file in a runtime that has none yet but can ask for it. Asks for it
/// then, once until the platform answers.
pub(crate) fn must_wait(data: &[u8]) -> bool {
    if !is_woff(data) || decoder().is_some() {
        return false;
    }
    if REQUESTED.with(Cell::get) {
        return true;
    }
    let Some(request) = REQUESTER.with(Cell::get) else {
        return false;
    };
    REQUESTED.with(|r| r.set(true));
    request();
    true
}

/// Whether the decoder was asked for and has not come yet: fonts waiting
/// for it keep waiting.
pub(crate) fn loading() -> bool {
    decoder().is_none() && REQUESTED.with(Cell::get)
}

/// The TrueType or OpenType data a WOFF or WOFF2 file holds, decompressed
/// (WOFF2's transformed glyph tables rebuilt). What [`set_decoder`] takes.
pub fn decode(data: &[u8]) -> Result<Vec<u8>, String> {
    let unwrapped = match data.get(..4) {
        Some(b"wOFF") => {
            // `wuff` reserves the size each table declares before inflating
            // it, so a few bytes could otherwise ask for gigabytes; and it
            // copies a table that is not smaller compressed at its compressed
            // size, so tables sharing one block of data could copy it past
            // what their sizes add up to.
            if let Some(size) = woff_tables_size(data)?.filter(|&size| size > MAX_WOFF_TABLES) {
                return Err(format!(
                    "the WOFF font's tables declare {size} bytes, more than a font may hold \
                     ({MAX_WOFF_TABLES})"
                ));
            }
            wuff::decompress_woff1(data)
        }
        Some(b"wOF2") => wuff::decompress_woff2(data),
        _ => return Err("not a WOFF or WOFF2 font".to_owned()),
    };
    unwrapped.map_err(|e| format!("the WOFF font does not decompress: {e:?}"))
}

/// The sizes a WOFF file's table directory declares, summed (`None` for a
/// directory cut short, which `wuff` rejects): after the 44-byte header,
/// 20 bytes a table, its `compLength` at 8 and `origLength` at 12. A table
/// larger compressed than it is, which the format does not allow, is an
/// error.
pub(super) fn woff_tables_size(data: &[u8]) -> Result<Option<u64>, String> {
    let field = |at: usize| Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?));
    let Some(tables) = data.get(12..14) else {
        return Ok(None);
    };
    let mut size = 0;
    for table in 0..usize::from(u16::from_be_bytes([tables[0], tables[1]])) {
        let at = 44 + table * 20;
        let (Some(compressed), Some(length)) = (field(at + 8), field(at + 12)) else {
            return Ok(None);
        };
        if compressed > length {
            return Err(format!(
                "the WOFF font's table {table} is larger compressed ({compressed} bytes) than it is \
                 ({length})"
            ));
        }
        size += u64::from(length);
    }
    Ok(Some(size))
}

/// What a test sets this thread's decoder state to: `decoder`, nothing
/// asked yet, and `requester`.
#[cfg(test)]
pub(crate) fn reset_for_test(decoder: Option<Decode>, requester: Option<fn()>) {
    DECODER.with(|d| d.set(decoder));
    REQUESTER.with(|r| r.set(requester));
    REQUESTED.with(|r| r.set(false));
}
