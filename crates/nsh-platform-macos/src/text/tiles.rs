//! Texts too long for one layer, drawn in tiles.
//!
//! Core Animation makes no backing store of 1 GiB or more: it never asks
//! the delegate of such a layer to draw, logs nothing, and the layer stays
//! empty. On a 2x screen a text 900 points wide gets there at 74,500
//! points, some 4,000 lines of a command's output.
//!
//! So the content layer of such a text ([`long`]) only says where the text
//! is, and holds a layer for each part of it that shows. A part that comes
//! into sight ([`revisit`]) is drawn in the frame that shows it, and goes
//! once it is more than a tile's height out of sight.
//!
//! Any other text stays in one layer, which a scroll only moves: a tile
//! that comes into sight has its glyphs to draw.

use std::cell::RefCell;

use nsh_platform_apple::layer_reach::{grow, intersection, meets};
use objc2::{
    rc::{Retained, Weak},
    runtime::ProtocolObject,
};
use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize};
use objc2_quartz_core::{CALayer, CALayerDelegate};
use rustc_hash::FxHashMap;

use crate::{
    sight::Sight,
    view::{NshView, ViewObj},
};

/// The bytes of a layer's picture from which on a text is drawn in tiles: a
/// little under the 1 GiB Core Animation refuses, counted as it does, 4 a
/// pixel whatever format the picture gets.
const LONG_BYTES: CGFloat = (1000 << 20) as CGFloat;

/// A tile's size in device pixels: as wide as most texts, so that a line is
/// drawn once, and a fraction of a window high.
const TILE_PX: CGSize = CGSize {
    width: 4096.0,
    height: 1024.0,
};

/// All of a text, to draw again ([`Tiles::show`]).
pub(crate) const ALL: CGRect = CGRect {
    origin: CGPoint::ZERO,
    size: CGSize {
        width: CGFloat::INFINITY,
        height: CGFloat::INFINITY,
    },
};

/// Whether a text whose content layer has `size` at `scale` pixels per
/// point is drawn in tiles.
pub(crate) fn long(size: CGSize, scale: CGFloat) -> bool {
    size.width * scale * size.height * scale * 4.0 >= LONG_BYTES
}

/// The tiles of a long text, sublayers of its content layer.
#[derive(Default)]
pub(crate) struct Tiles {
    /// Device pixels per point.
    density: CGFloat,
    /// By column and row.
    cells: FxHashMap<(u32, u32), Retained<CALayer>>,
}

impl Tiles {
    /// Shows what `sight` admits of the text in its content layer
    /// `content`, which `drawer` draws, and draws `changed` again (y down,
    /// in the text's space). Whether it made a tile.
    pub(crate) fn show(
        &mut self,
        content: &CALayer,
        drawer: &ProtocolObject<dyn CALayerDelegate>,
        density: CGFloat,
        sight: Sight,
        changed: Option<CGRect>,
    ) -> bool {
        if self.density != density {
            self.clear();
            self.density = density;
        }
        // From the view's top left, or from as far past it as a shadow
        // reaches.
        let whole = content.bounds();
        let (width, height) = (TILE_PX.width / density, TILE_PX.height / density);
        let area = |&(x, y): &(u32, u32)| {
            let start = CGPoint::new(
                whole.origin.x + CGFloat::from(x) * width,
                whole.origin.y + CGFloat::from(y) * height,
            );
            intersection(CGRect::new(start, CGSize::new(width, height)), whole)
        };
        let seen = match sight {
            Sight::Hidden => None,
            Sight::All => Some(whole),
            Sight::Within((x0, y0, x1, y1)) => intersection(
                CGRect::new(
                    CGPoint::new(x0.into(), y0.into()),
                    CGSize::new((x1 - x0).into(), (y1 - y0).into()),
                ),
                whole,
            ),
        };
        // A scroll to and fro over an edge finds the tile it left. One
        // that changed out of sight is drawn when it shows, if ever.
        let near = seen.map(|seen| grow(seen, if changed.is_some() { 0.0 } else { height }));
        self.cells.retain(|cell, layer| {
            let stays = match near {
                Some(near) => area(cell).is_some_and(|area| meets(area, near)),
                None => changed.is_none(),
            };
            if !stays {
                layer.removeFromSuperlayer();
            }
            stays
        });
        let Some(seen) = seen else {
            return false;
        };
        let range = |from: CGFloat, length: CGFloat, tile: CGFloat| {
            (from / tile) as u32..((from + length) / tile).ceil() as u32
        };
        let (left, top) = (
            seen.origin.x - whole.origin.x,
            seen.origin.y - whole.origin.y,
        );
        let mut made = false;
        for y in range(top, seen.size.height, height) {
            for x in range(left, seen.size.width, width) {
                let Some(area) = area(&(x, y)) else {
                    continue;
                };
                let layer = self.cells.entry((x, y)).or_insert_with(|| {
                    let layer = CALayer::new();
                    layer.setDelegate(Some(drawer));
                    layer.setContentsScale(density);
                    content.addSublayer(&layer);
                    made = true;
                    layer
                });
                if layer.frame() != area {
                    layer.setFrame(area);
                    layer.setNeedsDisplay();
                } else if changed.is_some_and(|changed| meets(area, changed)) {
                    layer.setNeedsDisplay();
                }
            }
        }
        made
    }

    /// Lets go of every tile.
    pub(crate) fn clear(&mut self) {
        for (_, layer) in self.cells.drain() {
            layer.removeFromSuperlayer();
        }
    }
}

thread_local! {
    /// The views whose text is drawn in tiles.
    static LONG: RefCell<Vec<Weak<ViewObj>>> = const { RefCell::new(Vec::new()) };
}

/// Has [`revisit`] look at `view`, whose text is drawn in tiles from now on.
pub(crate) fn watch(view: &NshView) {
    LONG.with_borrow_mut(|long| {
        // One that got short and long again since the last look is there.
        let listed = long.iter().filter_map(Weak::load);
        if !listed
            .filter_map(|v| NshView::from_ns(&v))
            .any(|v| v == *view)
        {
            long.push(view.weak());
        }
    });
}

/// Draws the parts of long texts that show since something moved
/// ([`crate::sight::moved`]).
pub(crate) fn revisit() {
    // Out of the list meanwhile: a text may get long as another is drawn.
    let mut long = LONG.take();
    long.retain(|view| {
        view.load()
            .and_then(|view| NshView::from_ns(&view))
            .is_some_and(|view| view.follow_sight())
    });
    LONG.with_borrow_mut(|added| {
        long.append(added);
        *added = long;
    });
}
