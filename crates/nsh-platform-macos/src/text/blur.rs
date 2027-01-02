//! The blurred shadow of a text painted off the main thread ([`raster`]),
//! cast from the glyphs' own pixels.
//!
//! Core Graphics blurs the shadow of each run it draws, at its full size: a
//! text of 40 colored spans on a 2x display is 40 blurs, each of twice the
//! style's radius. Here the glyphs are drawn without a shadow, and what
//! they cover is blurred once for the whole text and put under them. A
//! large radius is blurred at a half, a quarter… of the density, which
//! loses nothing a blur of that size would show.
//!
//! The blur is Core Graphics' own: a Gaussian of half the radius (in whole
//! pixels), cut at the radius, so a text that Core Animation draws
//! after all keeps its shadow.
//!
//! [`raster`]: super::raster

/// A shadow in a picture's pixels, y down.
#[derive(Clone, Copy, Debug)]
pub(super) struct Shadow {
    pub(super) dx: isize,
    pub(super) dy: isize,
    /// The radius in whole pixels, not zero.
    pub(super) radius: usize,
    /// Premultiplied: blue, green, red, alpha.
    pub(super) color: [u8; 4],
}

/// The most taps on each side of a kernel: a larger one halves the density
/// instead ([`Kernel::of`]), or is cut (a radius past any text's).
const TAPS: usize = 6;
/// The most times the density halves.
const MAX_LEVELS: u32 = 6;

/// One side of a symmetric kernel, from its center, in 1/256.
#[derive(Clone, Copy, Debug)]
struct Kernel {
    weights: [u16; TAPS + 1],
    taps: usize,
}

impl Kernel {
    /// The Gaussian of `sigma_sq` cut at `taps`, and its variance.
    fn cut(sigma_sq: f32, taps: usize) -> ([f32; TAPS + 1], f32) {
        let mut weights = [0.0; TAPS + 1];
        let (mut sum, mut variance) = (0.0, 0.0);
        for (i, w) in weights.iter_mut().enumerate().take(taps + 1) {
            let sq = (i * i) as f32;
            *w = (-sq / (2.0 * sigma_sq)).exp();
            let both = if i == 0 { *w } else { *w * 2.0 };
            sum += both;
            variance += both * sq;
        }
        weights.iter_mut().for_each(|w| *w /= sum);
        (weights, variance / sum)
    }

    /// The blur of `radius` pixels: how many times the density halves for
    /// it, and the kernel there.
    fn of(radius: usize) -> (u32, Self) {
        let levels = (radius / 3).max(1).ilog2().min(MAX_LEVELS);
        let r = radius as f32;
        if levels == 0 {
            return (0, Self::quantized(Self::cut(r * r / 4.0, radius).0, radius));
        }
        // What is left of the variance once halving and doubling again have
        // added theirs: a box and a triangle at each density.
        let scale = (1u32 << (2 * levels)) as f32;
        // The Gaussian of variance r²/4 cut at two deviations.
        let whole = r * r / 4.0 * 0.774 + r * 0.108;
        let wanted = (whole - (scale - 1.0) / 3.0) / scale;
        let taps = ((radius + (1 << levels) - 1) >> levels).min(TAPS);
        // A cut Gaussian has less variance than its own.
        let mut sigma_sq = wanted;
        for _ in 0..4 {
            sigma_sq *= wanted / Self::cut(sigma_sq, taps).1;
        }
        (levels, Self::quantized(Self::cut(sigma_sq, taps).0, taps))
    }

    /// In 1/256, adding up to 256.
    fn quantized(weights: [f32; TAPS + 1], taps: usize) -> Self {
        let mut out = [0u16; TAPS + 1];
        let mut sides = 0;
        for i in 1..=taps {
            out[i] = (weights[i] * 256.0).round() as u16;
            sides += 2 * out[i];
        }
        out[0] = 256 - sides;
        Kernel { weights: out, taps }
    }
}

/// A mask of `w` × `h` pixels.
struct Mask {
    data: Vec<u8>,
    w: usize,
    h: usize,
}

impl Mask {
    fn new(w: usize, h: usize) -> Self {
        Mask {
            data: vec![0; w * h],
            w,
            h,
        }
    }

    fn row(&self, y: usize) -> &[u8] {
        &self.data[y * self.w..][..self.w]
    }

    /// Row `y` of what is inside `pad` pixels on every side.
    fn middle(&mut self, y: usize, pad: usize) -> &mut [u8] {
        &mut self.data[(y + pad) * self.w + pad..][..self.w - 2 * pad]
    }
}

/// The rows and columns of `h` rows of `w` pixels `row` bytes apart that
/// something covers: `(x, y, w, h)`.
///
/// # Safety
///
/// `base` is readable memory of `h` rows of `row` bytes.
unsafe fn ink(
    base: *const u8,
    row: usize,
    (w, h): (usize, usize),
) -> Option<(usize, usize, usize, usize)> {
    // SAFETY: as the caller's.
    let line =
        |y: usize| unsafe { std::slice::from_raw_parts(base.add(y * row).cast::<[u8; 4]>(), w) };
    // Any channel: a premultiplied color has none where nothing covers.
    let any = |pixels: &[[u8; 4]]| {
        let all = pixels.iter().fold(0, |a, px| a | u32::from_ne_bytes(*px));
        all != 0
    };
    let top = (0..h).find(|y| any(line(*y)))?;
    let bottom = (top..h).rev().find(|y| any(line(*y)))?;
    // By 16 pixels: wide enough to add up quickly, narrow enough to leave
    // out most of an empty side.
    let mut columns = vec![0u32; w.div_ceil(16)];
    for y in top..=bottom {
        let (chunks, end) = line(y).as_chunks::<16>();
        for (column, pixels) in columns.iter_mut().zip(chunks) {
            let mut all = 0;
            for px in pixels {
                all |= u32::from_ne_bytes(*px);
            }
            *column |= all;
        }
        if let Some(column) = columns.get_mut(chunks.len()) {
            *column |= end.iter().fold(0, |a, px| a | u32::from_ne_bytes(*px));
        }
    }
    // To the pixel: the shadow's density halves from there, so it is the same
    // wherever its text is in a picture.
    let chunk = columns.iter().position(|c| *c != 0)? * 16;
    let first = |y| {
        line(y)[chunk..]
            .iter()
            .take(16)
            .position(|px| *px != [0; 4])
    };
    let left = chunk + (top..=bottom).filter_map(first).min()?;
    let right = (columns.iter().rposition(|c| *c != 0)? * 16 + 16).min(w);
    Some((left, top, right - left, bottom + 1 - top))
}

/// `a * b / 255`, rounded.
#[inline(always)]
fn mul(a: u8, b: u8) -> u8 {
    let n = a as u16 * b as u16 + 128;
    ((n + (n >> 8)) >> 8) as u8
}

/// Half of two rows of samples: each the mean of four, past the end none.
fn halve(a: &[u8], b: &[u8], to: &mut [u8]) {
    let (a, a_end) = a.as_chunks::<2>();
    let (b, b_end) = b.as_chunks::<2>();
    for ((to, a), b) in to.iter_mut().zip(a).zip(b) {
        let sum = a[0] as u16 + a[1] as u16 + b[0] as u16 + b[1] as u16;
        *to = ((sum + 2) >> 2) as u8;
    }
    if let ([a], [b]) = (a_end, b_end) {
        to[to.len() - 1] = ((*a as u16 + *b as u16 + 2) >> 2) as u8;
    }
}

/// Row `y` of a picture's mask once its density halves as many times as there
/// are `levels`, into `to`: each holds the two rows above it that make one of
/// its own. `source` writes the rows of the mask itself, none past its end.
fn halved(
    source: &impl Fn(usize, &mut [u8]),
    levels: &mut [[Vec<u8>; 2]],
    y: usize,
    to: &mut [u8],
) {
    let Some((pair, above)) = levels.split_last_mut() else {
        return source(y, to);
    };
    for (i, line) in pair.iter_mut().enumerate() {
        halved(source, above, 2 * y + i, line);
    }
    halve(&pair[0], &pair[1], to);
}

/// Samples blurred at a time.
const LANES: usize = 16;

/// `to` blurred by `kernel`: `near(k)` is readable for `to.len()` samples,
/// the ones `k` away.
///
/// # Safety
///
/// As above, for `k` up to the kernel's taps either way.
#[inline(always)]
unsafe fn convolve(to: &mut [u8], kernel: &Kernel, near: impl Fn(isize) -> *const u8) {
    let n = to.len();
    if n < LANES {
        for (i, to) in to.iter_mut().enumerate() {
            // SAFETY: as the caller's.
            let at = |k: isize| unsafe { *near(k).add(i) } as u16;
            let sum = (1..=kernel.taps).fold(at(0) * kernel.weights[0] + 128, |sum, k| {
                sum + (at(-(k as isize)) + at(k as isize)) * kernel.weights[k]
            });
            *to = (sum >> 8) as u8;
        }
        return;
    }
    let mut from = [(near(0), near(0)); TAPS + 1];
    for (k, pair) in from.iter_mut().enumerate().take(kernel.taps + 1) {
        *pair = (near(-(k as isize)), near(k as isize));
    }
    let taps = &from[1..=kernel.taps];
    let weights = &kernel.weights[1..=kernel.taps];
    let mut start = 0;
    while start < n {
        // At the end, the last samples again rather than one at a time.
        let at = start.min(n - LANES);
        // SAFETY: as the caller's: `at + LANES <= n`.
        let load = |p: *const u8| unsafe { p.add(at).cast::<[u8; LANES]>().read_unaligned() };
        let center = load(from[0].0);
        let mut sum = [0u16; LANES];
        for j in 0..LANES {
            sum[j] = center[j] as u16 * kernel.weights[0] + 128;
        }
        for ((a, b), weight) in taps.iter().zip(weights) {
            let (a, b) = (load(*a), load(*b));
            for j in 0..LANES {
                // At most 255 * 256 + 128 in all.
                sum[j] = sum[j].wrapping_add((a[j] as u16 + b[j] as u16).wrapping_mul(*weight));
            }
        }
        let mut out = [0u8; LANES];
        for j in 0..LANES {
            out[j] = (sum[j] >> 8) as u8;
        }
        to[at..at + LANES].copy_from_slice(&out);
        start += LANES;
    }
}

/// Blurs a mask that has the kernel's taps empty on every side, row by row.
struct Blur<'a> {
    mask: &'a Mask,
    kernel: Kernel,
    /// A row blurred up and down, with a margin of the taps left and right
    /// for the other way.
    across: Vec<u8>,
    empty: Vec<u8>,
}

impl<'a> Blur<'a> {
    fn new(mask: &'a Mask, kernel: Kernel) -> Self {
        Blur {
            mask,
            kernel,
            across: vec![0; mask.w + 2 * kernel.taps],
            empty: vec![0; mask.w],
        }
    }

    /// Row `y`, into `to`, as wide as the mask.
    fn row(&mut self, y: usize, to: &mut [u8]) {
        let (w, h, taps) = (self.mask.w, self.mask.h, self.kernel.taps);
        assert_eq!(to.len(), w);
        let rows = |k: isize| match y.checked_add_signed(k) {
            Some(y) if y < h => self.mask.row(y).as_ptr(),
            _ => self.empty.as_ptr(),
        };
        // SAFETY: rows of `w` samples.
        unsafe { convolve(&mut self.across[taps..taps + w], &self.kernel, rows) };
        // SAFETY: the row starts after its left margin.
        let middle = unsafe { self.across.as_ptr().add(taps) };
        // SAFETY: `k` is within the taps, the row's margins.
        unsafe { convolve(to, &self.kernel, |k| middle.offset(k)) };
    }
}

/// A blurred mask at twice the density of the one before it, between its
/// pixels' centers, row by row.
struct Double {
    /// The size of the one before.
    w: usize,
    h: usize,
    /// Its last even and its last odd row asked for, and which they are.
    kept: [(usize, Vec<u8>); 2],
    /// A row between two of them, and one sample past each end, as the last.
    line: Vec<u16>,
}

impl Double {
    fn new((w, h): (usize, usize)) -> Self {
        Double {
            w,
            h,
            kept: [0, 1].map(|_| (usize::MAX, vec![0; w])),
            line: vec![0; w + 2],
        }
    }
}

/// Row `y` of `blur` at the density of the last of `levels`, into `to`. Asked
/// for in order, each row before it is made once.
fn doubled(blur: &mut Blur<'_>, levels: &mut [Double], y: usize, to: &mut [u8]) {
    let Some((Double { w, h, kept, line }, before)) = levels.split_last_mut() else {
        return blur.row(y, to);
    };
    let near = y / 2;
    let far = if y.is_multiple_of(2) {
        near.saturating_sub(1)
    } else {
        (near + 1).min(*h - 1)
    };
    for n in [near, far] {
        let (at, row) = &mut kept[n % 2];
        if *at != n {
            doubled(blur, before, n, row);
            *at = n;
        }
    }
    let (near, far, w) = (&kept[near % 2].1, &kept[far % 2].1, *w);
    for ((to, near), far) in line[1..=w].iter_mut().zip(near).zip(far) {
        *to = 3 * *near as u16 + *far as u16;
    }
    line[0] = line[1];
    line[w + 1] = line[w];
    let pairs = to.as_chunks_mut::<2>().0;
    let (before, at, after) = (&line[..w], &line[1..=w], &line[2..]);
    for (((to, before), at), after) in pairs.iter_mut().zip(before).zip(at).zip(after) {
        *to = [
            ((3 * at + before + 8) >> 4) as u8,
            ((3 * at + after + 8) >> 4) as u8,
        ];
    }
}

/// Puts `color` under `pixels` as strong as `mask`. One plain loop, which
/// the compiler turns into vectors: leaving out the empty stretches costs
/// more than they do.
fn under(pixels: &mut [[u8; 4]], mask: &[u8], color: [u8; 4]) {
    for (px, mask) in pixels.iter_mut().zip(mask) {
        // What shows past the glyphs; no channel passes 255, as the colors
        // are premultiplied.
        let shown = mul(*mask, 255 - px[3]);
        *px = [
            px[0].saturating_add(mul(color[0], shown)),
            px[1].saturating_add(mul(color[1], shown)),
            px[2].saturating_add(mul(color[2], shown)),
            px[3].saturating_add(mul(color[3], shown)),
        ];
    }
}

/// BGRA pixels (premultiplied) in memory: where they start, how many bytes
/// apart their rows are, and how many they are (`w`, `h`).
#[derive(Clone, Copy, Debug)]
pub(super) struct Picture {
    pub(super) base: *mut u8,
    pub(super) row: usize,
    pub(super) size: (usize, usize),
}

impl Picture {
    /// Whether something covers a pixel at its left, top, right and bottom
    /// side.
    ///
    /// # Safety
    ///
    /// It is readable memory.
    pub(super) unsafe fn inked_sides(self) -> [bool; 4] {
        let (w, h) = self.size;
        if w == 0 || h == 0 {
            return [false; 4];
        }
        // SAFETY: as the caller's, for `x` and `y` inside it.
        let inked = |x: usize, y: usize| unsafe { *self.base.add(y * self.row + x * 4 + 3) } != 0;
        [
            (0..h).any(|y| inked(0, y)),
            (0..w).any(|x| inked(x, 0)),
            (0..h).any(|y| inked(w - 1, y)),
            (0..w).any(|x| inked(x, h - 1)),
        ]
    }
}

/// What casts a shadow: pictures beside each other, each with the place of
/// its top left, that leave nothing out of the box around them.
///
/// Kept apart rather than drawn as one: what stands around a text's picture
/// is a narrow strip of a few sides ([`raster`]).
///
/// [`raster`]: super::raster
pub(super) struct Source<'a>(pub(super) &'a [(Picture, usize, usize)]);

impl Source<'_> {
    /// As [`ink`], of all of them.
    ///
    /// # Safety
    ///
    /// They are readable memory.
    unsafe fn ink(&self) -> Option<(usize, usize, usize, usize)> {
        let mut all: Option<(usize, usize, usize, usize)> = None;
        for (picture, px, py) in self.0 {
            // SAFETY: as the caller's.
            let Some((x, y, w, h)) = (unsafe { ink(picture.base, picture.row, picture.size) })
            else {
                continue;
            };
            let (x, y) = (x + px, y + py);
            let (l, t, r, b) = all.unwrap_or((x, y, x + w, y + h));
            all = Some((l.min(x), t.min(y), r.max(x + w), b.max(y + h)));
        }
        all.map(|(l, t, r, b)| (l, t, r - l, b - t))
    }

    /// How much covers row `y` from `left` on, into `to`.
    ///
    /// # Safety
    ///
    /// They are readable memory.
    unsafe fn row(&self, y: usize, left: usize, to: &mut [u8]) {
        for (picture, px, py) in self.0 {
            let (w, h) = picture.size;
            let (from, end) = (left.max(*px), (left + to.len()).min(px + w));
            if y < *py || y >= py + h || from >= end {
                continue;
            }
            // SAFETY: as the caller's; the row and its part are inside.
            let pixels = unsafe {
                let at = picture.base.add((y - py) * picture.row + (from - px) * 4);
                std::slice::from_raw_parts(at.cast::<[u8; 4]>(), end - from)
            };
            for (to, px) in to[from - left..end - left].iter_mut().zip(pixels) {
                *to = px[3];
            }
        }
    }
}

/// Casts `shadow` from what covers `from` under what is in `to`, the picture
/// whose top left is at `from`'s (the offset makes up for any other place).
/// The one mask it keeps is at the density the blur is done at.
///
/// The density halves from a pixel of `from` on, which is returned, if
/// something casts: the first that is covered, or the one before it in step
/// with `grid`, the pixel of another cast that this one continues.
///
/// # Safety
///
/// All are memory of `h` rows of `row` bytes, the first `w * 4` of each this
/// call's alone; `to` is writable.
pub(super) unsafe fn cast(
    from: Source<'_>,
    to: Picture,
    shadow: Shadow,
    grid: Option<(isize, isize)>,
) -> Option<(isize, isize)> {
    // SAFETY: as the caller's.
    let (mut left, mut top, mut ink_w, mut ink_h) = unsafe { from.ink() }?;
    if let Some((x, y)) = grid {
        let step = 1 << Kernel::of(shadow.radius).0;
        let back = |at: usize, grid: isize| (at as isize - grid).rem_euclid(step) as usize;
        let (x, y) = (back(left, x).min(left), back(top, y).min(top));
        (left, top, ink_w, ink_h) = (left - x, top - y, ink_w + x, ink_h + y);
    }
    let row = |y: usize, to: &mut [u8]| {
        if y < ink_h {
            // SAFETY: as the caller's.
            unsafe { from.row(top + y, left, to) }
        } else {
            to.fill(0);
        }
    };
    let (levels, kernel) = Kernel::of(shadow.radius);
    let corner = |pad: usize| {
        (
            left as isize - pad as isize + shadow.dx,
            top as isize - pad as isize + shadow.dy,
        )
    };
    // Room for the blur, and one more which doubling spreads it to.
    let room = kernel.taps + usize::from(levels > 0);
    let (mut w, mut h) = (ink_w, ink_h);
    let mut pairs = Vec::new();
    for _ in 0..levels {
        pairs.push([vec![0; w], vec![0; w]]);
        (w, h) = (w.div_ceil(2), h.div_ceil(2));
    }
    let mut mask = Mask::new(w + 2 * room, h + 2 * room);
    for y in 0..h {
        halved(&row, &mut pairs, y, mask.middle(y, room));
    }
    drop(pairs);
    let mut blur = Blur::new(&mask, kernel);
    let (at, color) = (corner(room << levels), shadow.color);
    let size = |level: u32| (mask.w << level, mask.h << level);
    let mut doubles: Vec<_> = (0..levels).map(|level| Double::new(size(level))).collect();
    // SAFETY: as the caller's.
    unsafe {
        if levels == 0 {
            put(to, at, size(0), color, |y, to| blur.row(y, to));
        } else {
            put(to, at, size(levels), color, |y, to| {
                doubled(&mut blur, &mut doubles, y, to)
            });
        }
    }
    Some((left as isize, top as isize))
}

/// How many pixels from what casts it a shadow of `radius` reaches, at most,
/// and how many pixels each way one of the density it is blurred at is: past
/// the kernel's taps, it reaches one of those that doubling spreads it to,
/// and the one that what casts it is a part of.
pub(super) fn reach(radius: usize) -> (usize, usize) {
    let (levels, kernel) = Kernel::of(radius);
    let past = 2 * usize::from(levels > 0);
    ((kernel.taps + past) << levels, 1 << levels)
}

/// Puts `color` under `to` as strong as a mask of `w` × `h` with its top left
/// at `x` and `y`, whose rows `row` writes.
///
/// # Safety
///
/// As [`cast`]'s, of `to`.
unsafe fn put(
    to: Picture,
    (x, y): (isize, isize),
    (w, h): (usize, usize),
    color: [u8; 4],
    mut row: impl FnMut(usize, &mut [u8]),
) {
    let (left, right) = (x.max(0), (x + w as isize).min(to.size.0 as isize));
    if left >= right {
        return;
    }
    let mut mask = vec![0; w];
    for line in y.max(0)..(y + h as isize).min(to.size.1 as isize) {
        row((line - y) as usize, &mut mask);
        // SAFETY: as the caller's; inside the picture.
        let pixels = unsafe {
            let at = to.base.add(line as usize * to.row + left as usize * 4);
            std::slice::from_raw_parts_mut(at.cast::<[u8; 4]>(), (right - left) as usize)
        };
        under(
            pixels,
            &mask[(left - x) as usize..(right - x) as usize],
            color,
        );
    }
}

#[cfg(test)]
mod tests {
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_core_graphics::{
        CGBitmapContextCreate, CGColor, CGColorSpace, CGContext, CGImageAlphaInfo,
        CGImageByteOrderInfo, kCGColorSpaceSRGB,
    };

    use super::*;

    const W: usize = 260;
    const H: usize = 220;

    /// [`cast`] in one picture.
    unsafe fn cast_in(base: *mut u8, row: usize, size: (usize, usize), shadow: Shadow) {
        let picture = Picture { base, row, size };
        // SAFETY: as the caller's.
        unsafe { cast(Source(&[(picture, 0, 0)]), picture, shadow, None) };
    }

    /// The alpha of a few shapes with a shadow, by Core Graphics and by
    /// [`cast`].
    fn pictures(radius: usize, (dx, dy): (isize, isize)) -> [Vec<u8>; 2] {
        [true, false].map(|theirs| {
            let mut pixels = vec![0u8; W * H * 4];
            // SAFETY: a constant, and a bitmap of `H` tightly packed rows
            // that outlives its context.
            let cx = unsafe {
                let space = CGColorSpace::with_name(Some(kCGColorSpaceSRGB));
                CGBitmapContextCreate(
                    pixels.as_mut_ptr().cast(),
                    W,
                    H,
                    8,
                    W * 4,
                    space.as_deref(),
                    CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0,
                )
            }
            .unwrap();
            let c = Some(&*cx);
            if theirs {
                let color = CGColor::new_srgb(0.0, 0.0, 0.0, 1.0);
                let offset = CGSize::new(dx as f64, -dy as f64);
                CGContext::set_shadow_with_color(c, offset, radius as f64, Some(&color));
                // SAFETY: no auxiliary info.
                unsafe { CGContext::begin_transparency_layer(c, None) };
            }
            // Strokes as thin as a glyph's, at odd and even places, and a
            // block.
            for (x, y, w, h) in [(91, 100, 3, 30), (100, 99, 2, 31), (107, 114, 30, 3)] {
                let at = CGPoint::new(x as f64, y as f64);
                CGContext::fill_rect(c, CGRect::new(at, CGSize::new(w as f64, h as f64)));
            }
            let block = CGRect::new(CGPoint::new(145.0, 95.0), CGSize::new(23.0, 27.0));
            CGContext::fill_rect(c, block);
            if theirs {
                CGContext::end_transparency_layer(c);
            }
            CGContext::flush(c);
            drop(cx);
            if !theirs {
                let shadow = Shadow {
                    dx,
                    dy,
                    radius,
                    color: [0, 0, 0, 255],
                };
                // SAFETY: the picture's own pixels.
                unsafe { cast_in(pixels.as_mut_ptr(), W * 4, (W, H), shadow) };
            }
            pixels.as_chunks::<4>().0.iter().map(|px| px[3]).collect()
        })
    }

    /// Blurred at any density, a shadow is as Core Graphics casts it.
    #[test]
    fn a_blur_is_core_graphics_own() {
        for radius in [1, 2, 3, 5, 6, 8, 11, 12, 16, 23, 24, 31, 48, 64] {
            for offset in [(0, 0), (3, 5), (-7, 40)] {
                let [theirs, ours] = pictures(radius, offset);
                let off = |(a, b): (&u8, &u8)| a.abs_diff(*b);
                let worst = theirs.iter().zip(&ours).map(off).max().unwrap();
                // Exact but for rounding at the full density. Past it, in solid
                // black and for shapes larger than glyphs; Core Graphics' own
                // pictures of one shape differ by offset there.
                let most = if radius < 6 { 3 } else { 16 };
                assert!(worst <= most, "radius {radius} {offset:?}: off by {worst}");
            }
        }
    }

    /// A shadow is cut at its picture's sides, and one past them casts
    /// nothing.
    #[test]
    fn a_shadow_stays_in_its_picture() {
        for (dx, dy) in [(0, 0), (30, 0), (-30, 0), (0, 30), (0, -30), (500, -500)] {
            for radius in [1, 4, 8, 40, 5000] {
                // A picture of 24 by 10 pixels in the middle of a larger one.
                let (row, w, h) = (40 * 4, 24, 10);
                let mut pixels = vec![7u8; row * 30];
                for y in 10..20 {
                    pixels[y * row + 8 * 4..][..w * 4].fill(0);
                }
                let start = 10 * row + 8 * 4;
                pixels[start + 4 * row + 5 * 4..][..8].fill(255);
                let shadow = Shadow {
                    dx,
                    dy,
                    radius,
                    color: [10, 20, 30, 200],
                };
                // SAFETY: the rows of the picture are inside `pixels`.
                unsafe { cast_in(pixels.as_mut_ptr().add(start), row, (w, h), shadow) };
                for (i, px) in pixels.as_chunks::<4>().0.iter().enumerate() {
                    let (x, y) = (i % 40, i / 40);
                    if !(8..32).contains(&x) || !(10..20).contains(&y) {
                        assert_eq!(*px, [7; 4], "({x}, {y})");
                    }
                }
            }
        }
        // Nothing drawn, nothing cast.
        let mut empty = [0u8; 64];
        let shadow = Shadow {
            dx: 0,
            dy: 0,
            radius: 3,
            color: [255; 4],
        };
        // SAFETY: four rows of four pixels.
        unsafe { cast_in(empty.as_mut_ptr(), 16, (4, 4), shadow) };
        assert_eq!(empty, [0; 64]);
    }
}
