//! How many pixels resvg holds at once to draw a tree: a conservative
//! estimate made before drawing, so that an SVG of a few hundred bytes
//! cannot make the renderer allocate gigabytes.
//!
//! It follows resvg 0.51 (`render.rs`, `mask.rs`, `clip.rs`, `filter.rs` and
//! `path.rs`). Every isolated group (opacity, a clip path, a mask, filters, a
//! blend mode) is drawn into a layer of its own, alive while its children
//! draw into it, so nested groups add up (usvg nests elements up to 1024
//! deep). The layer is the group's layer box at the drawing's scale. Without
//! filters it is 2 pixels wider each side and only the part that shows in the
//! layer around it (at most the canvas). With filters it is at most 5 × the
//! canvas each way and is drawn without its rotation and skew, which are
//! undone on that limit too: a rotated one may be larger, and so may what is
//! nested in it. Once the children are drawn, a filter allocates the buffers
//! filtra plans for it, each at most the layer, a clip path a layer-sized
//! pixmap and an alpha mask per level of clipping, a mask a layer-sized
//! pixmap and its alpha masks beside what its content draws.
//! A pattern draws its tile (the pattern's box at the path's scale, not
//! clamped) whenever a path fills or strokes with it. An inline raster image
//! takes a pixmap of its own decoded size while it is drawn; a GIF adds the
//! decoder's RGBA frame and indexed buffer to that pixmap. The estimate adds
//! up what is alive at once along every nesting path, takes the largest sum,
//! and rounds sizes up. A nested SVG image is refused by the parser's
//! resolver (it would hide its tree from this estimate), so it counts as
//! over budget if one ever reaches the walker.
//!
//! The walk also finds the shapes that are too large for tiny-skia 0.12 to
//! fill ([`is_too_large`]), at the scale resvg draws them at.
//!
//! The same walk adds up the stack that resvg's calls take ([`super::stack`]).

use filtra::types::{Primitive, TransferFunction};
use resvg::{
    tiny_skia::{PathStroker, Rect, Transform},
    usvg,
};

use super::stack;

/// The most nodes the estimate visits, usvg's limit on a document's
/// elements: a drawing that visits more (shared patterns, masks and clip
/// paths count each time they are drawn) is refused, which also bounds the
/// time the estimate takes.
pub(super) const MAX_VISITS: u32 = 1_000_000;

/// The stack of the calls that draw what a pattern, a mask or an `feImage` holds.
const PART_NODES: usize = stack::PART + stack::NODES;

/// The stack of the calls that draw the children of a clip path, or of a group
/// in one.
const CLIPPED: usize = 2 * stack::PART;

/// What resvg takes at most at once to draw a tree.
pub(super) struct Peak {
    /// The pixels, beside the canvas.
    pub(super) pixels: f64,
    /// The bytes of stack.
    pub(super) stack: usize,
}

/// What resvg takes to draw `tree` with `transform` into a canvas of `size`
/// pixels; `None` when the drawing visits more than [`MAX_VISITS`] nodes, or
/// has a shape that is too large to fill.
pub(super) fn peak(tree: &usvg::Tree, transform: Transform, size: (u32, u32)) -> Option<Peak> {
    let size = (f64::from(size.0), f64::from(size.1));
    let clamp = Clamp {
        filtered: (5.0 * size.0, 5.0 * size.1),
        plain: size,
    };
    // resvg draws the root's children, not the root as a group.
    let mut walk = Walk {
        visits: 0,
        stack: stack::LEAF,
        most: 0,
        moved: 0.0,
    };
    let pixels = walk.nodes(tree.root(), &transform, &clamp, stack::NODES)?;
    Some(Peak {
        pixels,
        stack: walk.most,
    })
}

/// The largest a layer gets each way, in pixels (the sizes of resvg's
/// `Context`).
#[derive(Clone, Copy)]
struct Clamp {
    /// Of a group with filters (`max_bbox`).
    filtered: (f64, f64),
    /// Of a group without (`needed_bbox`): the layer it is drawn into.
    plain: (f64, f64),
}

impl Clamp {
    /// The limits in the space `ts` maps to: the box around each, rounded
    /// out.
    fn transform(self, ts: Transform) -> Self {
        let around = |size| {
            let (w, h) = extent(size, ts);
            (w.ceil() + 2.0, h.ceil() + 2.0)
        };
        Self {
            filtered: around(self.filtered),
            plain: around(self.plain),
        }
    }
}

/// How many regions, of two `f32`s, a filter's plan makes of a transfer
/// function.
fn regions(function: &TransferFunction) -> usize {
    match function {
        TransferFunction::Identity | TransferFunction::Linear { .. } => 1,
        TransferFunction::Table(values) | TransferFunction::Discrete(values) => values.len().max(1),
        TransferFunction::Gamma { .. } => 255,
    }
}

/// The size of the box around a box of `size` mapped by `ts`. Where the box
/// is does not count: at a large offset a thin one would round to nothing,
/// and resvg, which moves it to its layer first, draws it.
fn extent((w, h): (f64, f64), ts: Transform) -> (f64, f64) {
    let [sx, ky, kx, sy] = [ts.sx, ts.ky, ts.kx, ts.sy].map(|v| f64::from(v.abs()));
    (sx * w + kx * h, ky * w + sy * h)
}

/// How far from the top of a pixmap, up and down, tiny-skia can follow the
/// rows of a shape it fills with antialiasing: it counts four to a pixel in an
/// `i32`. Of a taller shape it mostly draws nothing, if it can draw at all.
const MAX_ROW: f64 = (1 << 29) as f64;

/// The leftmost pixel a shape starts at for tiny-skia, which keeps the edge as
/// an `i32` no less than -2,147,483,520. It keeps the width as another, so a
/// wider shape ends `i32::MAX` pixels from there: [`MIN_COLUMNS`] into the
/// pixmap, and what it fills goes on.
const MIN_COLUMN: f64 = MIN_COLUMNS - i32::MAX as f64;

/// The columns of a pixmap that are covered by a shape of any width.
const MIN_COLUMNS: f64 = 127.0;

/// The longest side of a tile or layer within the budget.
const MAX_LAYER_SIDE: f64 = super::MAX_LAYER_PIXELS as f64;

/// Whether `bounds`, the box of a shape's points, is too large for tiny-skia
/// to fill with antialiasing once `ts` maps it, in a layer of `clamp`, and in
/// groups that were `moved` by that much at most.
#[cold]
#[inline(never)]
fn is_too_large(bounds: Rect, ts: Transform, clamp: Clamp, moved: f32) -> bool {
    // tiny-skia skips a shape of no area.
    if bounds.width() == 0.0 || bounds.height() == 0.0 {
        return false;
    }
    let (width, height) = (f64::from(bounds.width()), f64::from(bounds.height()));
    let (w, h) = extent((width, height), ts);
    // Each point is rounded to an `f32` as it is mapped.
    let reach = reach(bounds.left(), bounds.top(), bounds.right(), bounds.bottom());
    let reach = f64::from(reach) / f64::from(1 << 20);
    let (x, y) = extent((reach, reach), ts);
    let (w, h) = (w + x, h + y);
    // A shape smaller than the range is in it, or beside the pixmap.
    let is_tall = h >= MAX_ROW;
    let is_wide = w >= -MIN_COLUMN && clamp.plain.0 > MIN_COLUMNS;
    if !is_tall && !is_wide {
        return false;
    }
    // How far from there resvg may draw it: in a layer, which starts
    // somewhere in the tile or the limits around it, and with the last bits of
    // each translation lost, in up to 2^15 groups one in another.
    let slack =
        MAX_LAYER_SIDE + clamp.filtered.0 + clamp.filtered.1 + f64::from(moved) / f64::from(1 << 9);
    let [sx, ky, kx, sy, tx, ty] = [ts.sx, ts.ky, ts.kx, ts.sy, ts.tx, ts.ty].map(f64::from);
    let (x, y) = (
        f64::from(bounds.left()) + width / 2.0,
        f64::from(bounds.top()) + height / 2.0,
    );
    let (x, y) = (sx * x + kx * y + tx, ky * x + sy * y + ty);
    let (w, h) = (w / 2.0 + slack, h / 2.0 + slack);
    // One beside the pixmap is not drawn.
    if x + w < 0.0 || y + h < 0.0 || x - w > clamp.plain.0 || y - h > clamp.plain.1 {
        return false;
    }
    (is_tall && y.abs() + h > MAX_ROW) || (is_wide && x - w < MIN_COLUMN)
}

/// The largest coordinate in a box of these sides, either way.
fn reach(left: f32, top: f32, right: f32, bottom: f32) -> f32 {
    larger(larger(right, -left), larger(bottom, -top))
}

/// `a.max(b)`, which is one instruction on arm64 but several on x86-64, where this is one.
/// There it is `b` if either is no number.
#[inline(always)]
fn larger(a: f32, b: f32) -> f32 {
    if cfg!(target_arch = "x86_64") {
        if a > b { a } else { b }
    } else {
        a.max(b)
    }
}

/// How far from the origin the points of a shape may be for it to be far from
/// too large in `ts` wherever they are, as nearly every shape is.
fn small_reach(ts: &Transform) -> f32 {
    let scale = larger(ts.sx.abs() + ts.kx.abs(), ts.ky.abs() + ts.sy.abs());
    (1 << 26) as f32 / scale
}

/// [`is_too_large`] for the fill and the stroke of `path`.
#[cold]
#[inline(never)]
fn is_path_too_large(path: &usvg::Path, ts: Transform, clamp: Clamp, moved: f32) -> bool {
    // Only antialiasing counts rows in quarters.
    if !path.is_visible() || !path.rendering_mode().use_shape_antialiasing() {
        return false;
    }
    let data = path.data();
    if path.fill().is_some() && is_too_large(data.bounds(), ts, clamp, moved) {
        return true;
    }
    let Some(stroke) = path.stroke() else {
        return false;
    };
    let mut stroke = stroke.to_tiny_skia();
    // tiny-skia draws a stroke up to a pixel wide as lines, which it clips
    // to the pixmap first. One that is about a pixel wide is either.
    let side = |x: f32, y: f32| {
        let (x, y) = ((x * stroke.width).abs(), (y * stroke.width).abs());
        x.max(y) + x.min(y) / 2.0
    };
    if side(ts.sx, ts.ky).max(side(ts.kx, ts.sy)) < 0.999 {
        return false;
    }
    // It fills the outline of a wider one, whose points are at most the miter
    // limit times the width from the path's, and the control points of its
    // curves at most three times as far out as those. The outline itself may
    // take long to make, so only where that is too large.
    let bounds = data.bounds();
    let pen = 3.0 * stroke.width * stroke.miter_limit;
    let around = bounds.outset(bounds.width() + pen, bounds.height() + pen);
    if around.is_some_and(|around| !is_too_large(around, ts, clamp, moved)) {
        return false;
    }
    // A dash's caps may pass the outline of the whole path by less than the
    // width.
    let caps = stroke.dash.take().map_or(0.0, |_| stroke.width);
    let scale = PathStroker::compute_resolution_scale(&ts);
    let Some(outline) = data.stroke(&stroke, scale) else {
        // tiny-skia does not draw it either, but may draw its dashes.
        return caps > 0.0;
    };
    let bounds = outline.bounds().outset(caps, caps);
    bounds.is_none_or(|bounds| is_too_large(bounds, ts, clamp, moved))
}

/// The walk over a tree, counting the nodes it visits.
struct Walk {
    visits: u32,
    /// The stack of the calls of resvg around what is visited.
    stack: usize,
    /// The most there was.
    most: usize,
    /// How far a group was moved at most, in pixels.
    moved: f32,
}

impl Walk {
    /// Goes into a call of resvg that takes `stack` bytes.
    fn enter(&mut self, stack: usize) {
        self.stack += stack;
        self.most = self.most.max(self.stack);
    }

    /// Notes where `ts` places a group.
    fn place(&mut self, ts: &Transform) {
        self.moved = larger(ts.ty.abs(), larger(ts.tx.abs(), self.moved));
    }

    /// Counts work as slow as visiting `nodes` nodes.
    fn charge(&mut self, nodes: usize) -> Option<()> {
        let nodes = u32::try_from(nodes).unwrap_or(u32::MAX);
        self.visits = self.visits.saturating_add(nodes);
        (self.visits <= MAX_VISITS).then_some(())
    }

    /// The children of `parent`, drawn one after another.
    /// The calls that draw them take `stack` bytes.
    fn nodes(
        &mut self,
        parent: &usvg::Group,
        ts: &Transform,
        clamp: &Clamp,
        stack: usize,
    ) -> Option<f64> {
        self.enter(stack);
        let mut peak = 0.0f64;
        let small = small_reach(ts);
        self.charge(parent.children().len())?;
        for node in parent.children() {
            let cost = match node {
                usvg::Node::Group(group) => self.group(group, ts, clamp)?,
                usvg::Node::Path(path) => self.paints(path, ts, clamp, small)?,
                usvg::Node::Text(text) => self.group(text.flattened(), ts, clamp)?,
                usvg::Node::Image(image) => self.image(image, ts, clamp, small)?,
            };
            peak = peak.max(cost);
        }
        self.stack -= stack;
        Some(peak)
    }

    /// An image: its decoded pixmap while it is drawn. A nested SVG
    /// document is refused by the resolver; should one reach here, it is
    /// over budget (its own tree and layers were never walked).
    #[inline(never)]
    fn image(
        &mut self,
        image: &usvg::Image,
        ts: &Transform,
        clamp: &Clamp,
        small: f32,
    ) -> Option<f64> {
        self.most = self.most.max(self.stack + stack::IMAGE);
        let (size, pixel) = match image.kind() {
            usvg::ImageKind::SVG(_) => return Some(f64::MAX),
            // resvg decodes a GIF's first frame at the frame's own size, which
            // may exceed the logical screen `imagesize` reports. Its RGBA
            // frame, indexed buffer and resvg's pixmap are alive together
            // (9 bytes a pixel, 2.25 layer pixels).
            usvg::ImageKind::GIF(data) => (gif_size(data.as_slice()), 9.0 / 4.0),
            usvg::ImageKind::JPEG(data)
            | usvg::ImageKind::PNG(data)
            | usvg::ImageKind::WEBP(data) => {
                let size = imagesize::blob_size(data.as_slice()).ok();
                (
                    size.map(|size| (size.width as f32, size.height as f32)),
                    1.0,
                )
            }
        };
        let Some((w, h)) = size else {
            return Some(0.0);
        };
        // resvg fills the box of its pixels with it.
        let is_small = larger(w, h) < small;
        if !is_small
            && image.is_visible()
            && Rect::from_xywh(0.0, 0.0, w, h)
                .is_some_and(|bounds| is_too_large(bounds, *ts, *clamp, self.moved))
        {
            return None;
        }
        Some(f64::from(w) * f64::from(h) * pixel)
    }

    /// A group: its layer when it is isolated, beside its children and then
    /// its filters, clip path and mask, one after another.
    fn group(&mut self, group: &usvg::Group, ts: &Transform, clamp: &Clamp) -> Option<f64> {
        let ts = ts.pre_concat(group.transform());
        self.place(&ts);
        if !group.should_isolate() {
            return self.nodes(group, &ts, clamp, stack::NODES);
        }
        self.layer(group, &ts, clamp)
    }

    /// An isolated group, drawn with `ts`. Not a part of [`Self::group`], so
    /// that the calls of the groups that are not isolated stay small.
    #[inline(never)]
    fn layer(&mut self, group: &usvg::Group, ts: &Transform, clamp: &Clamp) -> Option<f64> {
        if group.filters().is_empty() {
            return self.isolated(group, ts, clamp, clamp.plain);
        }
        // A group with filters is drawn scaled only: resvg takes the rotation
        // and skew that remain out of the transform, and out of the limits.
        let (sx, sy) = (ts.sx.hypot(ts.ky), ts.kx.hypot(ts.sy));
        let rest = Transform::from_row(ts.sx / sx, ts.ky / sx, ts.kx / sy, ts.sy / sy, 0.0, 0.0);
        let Some(back) = rest.invert() else {
            return Some(0.0);
        };
        let ts = back.pre_concat(*ts);
        self.place(&ts);
        let clamp = clamp.transform(back);
        self.isolated(group, &ts, &clamp, clamp.filtered)
    }

    /// The layer of a group, at most `limit`, that is drawn with `ts`.
    #[inline(always)]
    fn isolated(
        &mut self,
        group: &usvg::Group,
        ts: &Transform,
        clamp: &Clamp,
        limit: (f64, f64),
    ) -> Option<f64> {
        // resvg draws nothing of a group without a box.
        let Some(bbox) = group.layer_bounding_box() else {
            return Some(0.0);
        };
        let (w, h) = extent((f64::from(bbox.width()), f64::from(bbox.height())), *ts);
        let size = ((w.ceil() + 4.0).min(limit.0), (h.ceil() + 4.0).min(limit.1));
        let clamp = &Clamp {
            plain: size,
            ..*clamp
        };
        let layer = size.0 * size.1;
        let mut after = self.nodes(group, ts, clamp, stack::NODES)?;
        for filter in group.filters() {
            after = after.max(self.filter(filter, *ts, size)?);
        }
        if let Some(clip) = group.clip_path() {
            after = after.max(self.clip(clip, ts, layer, clamp)?);
        }
        if let Some(mask) = group.mask() {
            after = after.max(self.mask(mask, ts, layer, clamp)?);
        }
        Some(layer + after)
    }

    /// A filter on a layer of `size`: the buffers filtra plans for the
    /// results its primitives read later, none larger than the layer, beside
    /// what one primitive works in, and the plan itself.
    fn filter(
        &mut self,
        filter: &usvg::filter::Filter,
        ts: Transform,
        size: (f64, f64),
    ) -> Option<f64> {
        // Every use plans the filter anew, here and in resvg: it copies the
        // inputs, matrices and transfer functions, and looks for a buffer for
        // each node among those of the others.
        let nodes = filter.nodes();
        self.charge(nodes.len().saturating_mul(1 + nodes.len() / 256))?;
        // The plan lives while an `feImage` in it draws, so nested ones add
        // up: at most a KiB of steps for a node.
        let mut plan = 256.0 * nodes.len() as f64;
        for node in nodes {
            self.charge(node.inputs.len())?;
            // Its id, and what a merge borrows of it.
            plan += 16.0 * node.inputs.len() as f64;
            match &node.primitive {
                Primitive::ConvolveMatrix(matrix) => {
                    self.charge(matrix.kernel.len())?;
                    plan += matrix.kernel.len() as f64;
                }
                Primitive::ComponentTransfer(transfer) => {
                    for function in [
                        &transfer.red,
                        &transfer.green,
                        &transfer.blue,
                        &transfer.alpha,
                    ] {
                        let regions = regions(function);
                        self.charge(regions / 16)?;
                        plan += 2.0 * regions as f64;
                    }
                }
                _ => {}
            }
        }
        let (w, h) = size;
        let (sx, sy) = ts.get_scale();
        // Where the region falls does not change how many buffers there are.
        // The plan is dropped here, before the walk goes on into an `feImage`.
        let buffers = filtra::Plan::new(
            filter,
            filtra::Transform::new(sx, sy, 0.0, 0.0),
            w as u32,
            h as u32,
        )
        .buffer_count() as f64;
        // A buffer that grows is alive beside the one it replaces.
        let mut scratch = w * h;
        let bordered = (w + 64.0) * (h + 64.0);
        let blur = |x: f32, y: f32| {
            // Two planes. Along an axis of a small deviation they are not
            // shrunk; with one deviation both are a quarter or less.
            let (x, y) = (x * sx, y * sy);
            let even = (x - y).abs() <= 0.001 * x.max(y);
            let planes = if even { 1.0 } else { 2.0 };
            planes * bordered
        };
        let mut content = 0.0f64;
        for node in nodes {
            match &node.primitive {
                // `feImage` draws its content into its buffer, its layers
                // clamped to it.
                Primitive::Image(root) => {
                    let clamp = Clamp {
                        filtered: size,
                        plain: size,
                    };
                    let ts = Transform::from_scale(sx, sy);
                    // resvg puts it where the filter's region starts, which
                    // may be anywhere.
                    let moved = std::mem::replace(&mut self.moved, f32::INFINITY);
                    content = content.max(self.nodes(root, &ts, &clamp, PART_NODES)?);
                    self.moved = moved;
                }
                Primitive::GaussianBlur(b) => {
                    scratch = scratch.max(blur(b.std_dev_x, b.std_dev_y));
                }
                Primitive::DropShadow(b) => {
                    scratch = scratch.max(blur(b.std_dev_x, b.std_dev_y));
                }
                // The image after its vertical pass, and a window of rows as
                // high as the image, which may be copied as it grows.
                Primitive::Morphology(_) => scratch = scratch.max(2.5 * bordered),
                // A row of `f32` channels for each row of the matrix. One of
                // another size than its order is ignored.
                Primitive::ConvolveMatrix(matrix) => {
                    let (columns, rows) = (f64::from(matrix.order_x), f64::from(matrix.order_y));
                    if columns * rows == matrix.kernel.len() as f64 {
                        scratch = scratch.max(rows * 4.0 * (w + columns + 64.0));
                    }
                }
                _ => {}
            }
        }
        Some(buffers * w * h + scratch + plan + content)
    }

    /// A clip path on a layer: a layer-sized pixmap and the alpha mask made
    /// of it, beside what its children take and then its own clip path.
    fn clip(
        &mut self,
        clip: &usvg::ClipPath,
        ts: &Transform,
        layer: f64,
        clamp: &Clamp,
    ) -> Option<f64> {
        let inner = ts.pre_concat(clip.transform());
        self.place(&inner);
        let children = self.clipped(clip.root(), &inner, layer, clamp)?;
        let nested = match clip.clip_path() {
            Some(clip) => {
                self.stack += stack::PART;
                let nested = self.clip(clip, ts, layer, clamp)?;
                self.stack -= stack::PART;
                nested
            }
            None => 0.0,
        };
        Some(1.25 * layer + children.max(nested))
    }

    /// The children of a clip path: a group with a clip path of its own is
    /// drawn into a layer-sized pixmap and clipped there.
    fn clipped(
        &mut self,
        parent: &usvg::Group,
        ts: &Transform,
        layer: f64,
        clamp: &Clamp,
    ) -> Option<f64> {
        self.enter(CLIPPED);
        let mut peak = 0.0f64;
        let small = small_reach(ts);
        self.charge(parent.children().len())?;
        for node in parent.children() {
            let cost = match node {
                usvg::Node::Group(group) => {
                    let ts = ts.pre_concat(group.transform());
                    self.place(&ts);
                    let children = self.clipped(group, &ts, layer, clamp)?;
                    match group.clip_path() {
                        Some(clip) => layer + children.max(self.clip(clip, &ts, layer, clamp)?),
                        None => children,
                    }
                }
                usvg::Node::Path(path) => self.paints(path, ts, clamp, small)?,
                usvg::Node::Text(text) => self.clipped(text.flattened(), ts, layer, clamp)?,
                usvg::Node::Image(image) => self.image(image, ts, clamp, small)?,
            };
            peak = peak.max(cost);
        }
        self.stack -= CLIPPED;
        Some(peak)
    }

    /// A mask on a layer: a layer-sized pixmap, beside an alpha mask while
    /// its content draws into it, then its own mask, then the mask made of
    /// it.
    fn mask(
        &mut self,
        mask: &usvg::Mask,
        ts: &Transform,
        layer: f64,
        clamp: &Clamp,
    ) -> Option<f64> {
        if !mask.root().has_children() {
            return Some(0.0);
        }
        // Its alpha mask is its region, filled.
        let region = mask.rect();
        let reach = reach(region.left(), region.top(), region.right(), region.bottom());
        let is_small = reach < small_reach(ts);
        if !is_small && is_too_large(region.to_rect(), *ts, *clamp, self.moved) {
            return None;
        }
        let content = self.nodes(mask.root(), ts, clamp, PART_NODES)?;
        let nested = match mask.mask() {
            Some(mask) => {
                self.stack += stack::PART;
                let nested = self.mask(mask, ts, layer, clamp)?;
                self.stack -= stack::PART;
                nested
            }
            None => 0.0,
        };
        Some(1.25 * layer + content.max(nested))
    }

    /// A path's fill and stroke. Points less than `small` from the origin make
    /// no shape that is too large ([`small_reach`]).
    #[inline(always)]
    fn paints(
        &mut self,
        path: &usvg::Path,
        ts: &Transform,
        clamp: &Clamp,
        small: f32,
    ) -> Option<f64> {
        let (fill, stroke) = (path.fill(), path.stroke());
        // `small` leaves room for three times as far ([`is_path_too_large`]).
        let pen = stroke.map_or(0.0, |s| s.width().get() * s.miterlimit().get());
        let bounds = path.data().bounds();
        let reach = reach(bounds.left(), bounds.top(), bounds.right(), bounds.bottom());
        let is_small = reach + pen < small;
        if !is_small {
            // It may take the outline of the path to tell.
            self.charge(path.data().len() / 16)?;
            if is_path_too_large(path, *ts, *clamp, self.moved) {
                return None;
            }
        }
        let mut peak = 0.0;
        for paint in [fill.map(|f| f.paint()), stroke.map(|s| s.paint())] {
            if let Some(paint) = paint
                && !matches!(paint, usvg::Paint::Color(_))
            {
                peak = self.paint(paint, ts, clamp)?.max(peak);
            }
        }
        Some(peak)
    }

    /// What a path is filled or stroked with: a pattern draws its content into
    /// a tile of its own, the pattern's box at the path's scale, and a gradient
    /// copies its stops.
    #[inline(never)]
    fn paint(&mut self, paint: &usvg::Paint, ts: &Transform, clamp: &Clamp) -> Option<f64> {
        let pattern = match paint {
            usvg::Paint::Color(_) => return Some(0.0),
            usvg::Paint::LinearGradient(gradient) => return self.stops(gradient),
            usvg::Paint::RadialGradient(gradient) => return self.stops(gradient),
            usvg::Paint::Pattern(pattern) => pattern,
        };
        let (sx, sy) = ts.pre_concat(pattern.transform()).get_scale();
        let rect = pattern.rect();
        let (w, h) = ((rect.width() * sx).round(), (rect.height() * sy).round());
        // resvg draws nothing of a tile smaller than a pixel.
        if w < 1.0 || h < 1.0 {
            return Some(0.0);
        }
        let ts = Transform::from_scale(w / rect.width(), h / rect.height());
        let size = (f64::from(w), f64::from(h));
        let clamp = Clamp {
            plain: size,
            ..*clamp
        };
        Some(size.0 * size.1 + self.nodes(pattern.root(), &ts, &clamp, PART_NODES)?)
    }

    /// A gradient's stops, copied a few times. In linear RGB resvg puts up to
    /// 255 more between two of them.
    fn stops(&mut self, gradient: &usvg::BaseGradient) -> Option<f64> {
        let stops = gradient.stops().len();
        let (work, pixels) = match gradient.color_interpolation() {
            usvg::ColorInterpolation::SRGB => (0, 64.0),
            usvg::ColorInterpolation::LinearRGB => (4, 4096.0),
        };
        self.charge(stops.saturating_mul(work))?;
        Some(stops as f64 * pixels)
    }
}

/// The size of a GIF's first frame as resvg decodes it: the frame's Image
/// Descriptor size (not the logical screen `imagesize` reads).
fn gif_size(data: &[u8]) -> Option<(f32, f32)> {
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    let mut decoder = options.read_info(std::io::Cursor::new(data)).ok()?;
    let frame = decoder.next_frame_info().ok()??;
    Some((f32::from(frame.width), f32::from(frame.height)))
}
