//! Local bench timers (#2066, not for merge): phases of the engine's commit.
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

pub static SLOTS: [AtomicU64; 14] = [const { AtomicU64::new(0) }; 14];
pub const NAMES: [&str; 14] = [
    "render", "dirty", "layout", "round", "measure", "text_layout", "core_commit", "ops_apply", "flush_text",
    "r_drain_views", "r_render_dirty", "r_after", "r_flush_renders", "r_retags",
];
pub const R_DRAIN: usize = 9;
pub const R_DIRTY: usize = 10;
pub const R_AFTER: usize = 11;
pub const R_FLUSH: usize = 12;
pub const R_RETAGS: usize = 13;
pub const RENDER: usize = 0;
pub const DIRTY: usize = 1;
pub const LAYOUT: usize = 2;
pub const ROUND: usize = 3;
pub const MEASURE: usize = 4;
pub const TEXT_LAYOUT: usize = 5;
pub const CORE_COMMIT: usize = 6;
pub const OPS_APPLY: usize = 7;
pub const FLUSH_TEXT: usize = 8;

pub struct Timer(usize, Instant);
#[inline]
pub fn timer(slot: usize) -> Timer {
    Timer(slot, Instant::now())
}
impl Drop for Timer {
    fn drop(&mut self) {
        SLOTS[self.0].fetch_add(self.1.elapsed().as_nanos() as u64, Relaxed);
    }
}
/// The phases since the last take, in ms.
pub fn take() -> String {
    let mut s = String::new();
    for (i, slot) in SLOTS.iter().enumerate() {
        let ns = slot.swap(0, Relaxed);
        s.push_str(&format!("{} {:.2} ", NAMES[i], ns as f64 / 1e6));
    }
    s
}
