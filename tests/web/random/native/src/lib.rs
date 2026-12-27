//! `Random`: whether each getrandom an app's crates may use fills a buffer.

use nsh_core::prelude::*;

/// The UI set.
#[native_module("fixture/random")]
fn native(registry: &mut Registry) {
    registry.module::<Random>();
}

/// Asks for random bytes.
#[module]
pub struct Random;

/// More than one `crypto.getRandomValues` call gives (65,536 bytes), so the
/// page fills it in parts.
const LEN: usize = 70_000;

/// Whether `bytes`, zeros before, were filled to the end.
fn filled(bytes: &[u8]) -> bool {
    bytes[..32].iter().any(|b| *b != 0) && bytes[LEN - 32..].iter().any(|b| *b != 0)
}

#[module]
impl Random {
    /// Whether getrandom 0.3 fills a buffer.
    pub fn fills03() -> bool {
        let mut bytes = vec![0; LEN];
        getrandom::fill(&mut bytes).is_ok() && filled(&bytes)
    }

    /// Whether getrandom 0.4 fills a buffer.
    pub fn fills04() -> bool {
        let mut bytes = vec![0; LEN];
        getrandom_04::fill(&mut bytes).is_ok() && filled(&bytes)
    }
}
