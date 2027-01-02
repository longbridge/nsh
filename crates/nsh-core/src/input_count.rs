//! The count an input and its platform exchange: how often the user edited it
//! (low bits), and the serial of the last value it took from the app (high
//! bits). The serial tells the core which text an edit was made on.

/// The bits that count edits.
pub(crate) const EDITS: u32 = (1 << 24) - 1;

/// Whether a value sent with `count` is based on fewer edits than the user
/// made in the input, whose own count is `held`. An input that takes the
/// value takes `count` with it, also when it shows that text already.
#[cfg(test)]
pub(crate) const fn is_stale(count: u32, held: u32) -> bool {
    count & EDITS < held & EDITS
}

/// Whether two counts are of the same edit, whatever value each names.
pub(crate) const fn same_edits(a: u32, b: u32) -> bool {
    a & EDITS == b & EDITS
}

pub(crate) const fn serial(count: u32) -> u32 {
    count >> 24
}

/// Seven bits: Android's count is a signed integer.
pub(crate) const fn next_serial(serial: u32) -> u32 {
    (serial + 1) & 0x7f
}

pub(crate) const fn with_serial(count: u32, serial: u32) -> u32 {
    count & EDITS | serial << 24
}
