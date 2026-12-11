//! Scrolling on its own while a drag selects past the viewport's edge: what
//! the `Editor` and the `RichEditor` share of it.

use nsh_core::{
    geometry::{Point, Points, px},
    prelude::Spawned,
};

/// How often a drag past the viewport's edge scrolls (about a frame).
pub(crate) const AUTOSCROLL_PERIOD_MS: u64 = 16;
/// How far inside the viewport's edges a drag starts scrolling, and how
/// fast it scrolls: the core's, which a drag and drop scrolls by too.
pub(crate) use nsh_core::scroll::{AUTOSCROLL_INNER_ZONE, edge_speed};

/// A drag scrolling on its own past the viewport's edge.
pub(crate) struct AutoScroll {
    /// The pointer's last position in the root view.
    pub(crate) page: Point<Points>,
    /// How far each period scrolls, per axis.
    pub(crate) speed: Point<Points>,
    /// The timer, while it scrolls.
    pub(crate) task: Option<Spawned<()>>,
}

impl Default for AutoScroll {
    fn default() -> Self {
        AutoScroll {
            page: Point::new(px(0.0), px(0.0)),
            speed: Point::new(px(0.0), px(0.0)),
            task: None,
        }
    }
}

impl AutoScroll {
    /// Stops scrolling.
    pub(crate) fn stop(&mut self) {
        self.speed = Point::new(px(0.0), px(0.0));
        if let Some(task) = self.task.take() {
            task.cancel();
        }
    }
}
