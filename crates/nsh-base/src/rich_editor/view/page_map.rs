//! Between the root view's points and the content box's, in zoomed scroll
//! views too.

use nsh_core::prelude::*;

/// How the root view's points and the content box's map to each other.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PageMap {
    /// A content point less the same root point without the zoom.
    shift: Point<Points>,
    /// The zoom the content shows at: root points to a content point.
    scale: f32,
}

impl PageMap {
    /// The content point `at` is at `page` in the root view, shown at
    /// `scale`.
    pub(crate) fn new(at: Point<Points>, page: Point<Points>, scale: f32) -> Self {
        Self {
            shift: at - page * scale.recip(),
            scale,
        }
    }

    /// A content point less the same root point without the zoom.
    pub(crate) fn shift(self) -> Point<Points> {
        self.shift
    }

    /// The map once the content scrolled down by `by`.
    pub(crate) fn scrolled(self, by: Points) -> Self {
        Self {
            shift: Point::new(self.shift.x, self.shift.y + by),
            ..self
        }
    }

    pub(crate) fn to_content(self, page: Point<Points>) -> Point<Points> {
        page * self.scale.recip() + self.shift
    }

    pub(crate) fn to_page(self, at: Point<Points>) -> Point<Points> {
        (at - self.shift) * self.scale
    }

    /// How far `by` in the content goes in the root view.
    pub(crate) fn way_to_page(self, by: Point<Points>) -> Point<Points> {
        by * self.scale
    }

    pub(crate) fn box_to_page(self, b: Bounds<Points>) -> Bounds<Points> {
        Bounds::new(self.to_page(b.origin), b.size * self.scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_map_goes_both_ways_at_every_zoom() {
        let at = |x: f32, y: f32| Point::new(px(x), px(y));
        for (scale, page, size) in [
            (0.5, at(105.0, 210.0), Size::new(px(4.0), px(8.0))),
            (1.0, at(110.0, 220.0), Size::new(px(8.0), px(16.0))),
            (2.0, at(120.0, 240.0), Size::new(px(16.0), px(32.0))),
        ] {
            // The content's top left is at (100, 200), then 30 points of it
            // scroll away: what was at y 50 is at y 20 of what shows.
            let map = PageMap::new(at(0.0, 0.0), at(100.0, 200.0), scale).scrolled(px(30.0));
            let b = Bounds::new(at(10.0, 50.0), Size::new(px(8.0), px(16.0)));
            assert_eq!(map.box_to_page(b), Bounds::new(page, size), "at {scale}");
            assert_eq!(map.to_content(page), b.origin, "at {scale}");
        }
    }
}
