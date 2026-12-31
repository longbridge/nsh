//! The drawings [`crate::element::svg`]s show, parsed once per source and
//! kept in the decoded images' budget (`docs/dev/images.md`): an entry is
//! leased while an element shows it and shared by every size, as it is
//! vector.

use std::sync::{Arc, LazyLock, Weak};

use crate::{
    canvas::Drawing,
    image::{
        ImageData, Lease, MemoryCache,
        loader::{Context, Location, Priority, ReadHandler, Stale, loader},
    },
};

struct StaleDrawings(MemoryCache<String, Arc<Drawing>>);

impl Stale for StaleDrawings {
    fn stale(&self, source: &str) {
        self.0.retire_where(|key| key.as_str() == source);
    }

    fn holds(&self, source: &str) -> bool {
        self.0.contains(&source.to_owned())
    }
}

/// The drawings by source key.
fn drawings() -> &'static MemoryCache<String, Arc<Drawing>> {
    static DRAWINGS: LazyLock<Arc<StaleDrawings>> = LazyLock::new(|| {
        let cache = MemoryCache::with_on_evict(crate::image::budget(), |key: &String, _| {
            loader().forget_if_unused(key);
        });
        let stale = Arc::new(StaleDrawings(cache));
        loader().watch_stale(Arc::downgrade(&stale) as Weak<dyn Stale>);
        stale
    });
    &DRAWINGS.0
}

/// The drawing of `location` and its source key here and now: in memory
/// (including the last known version of an unbundled file), or parsed from the
/// bytes it carries (inline markup).
pub(crate) fn now_keyed(
    location: &Location,
    context: &Context,
) -> Option<(Arc<Drawing>, String, Lease)> {
    let key = match location {
        Location::File(path) if !context.bundled(path) => loader().file_key(path)?,
        _ => location.key(),
    };
    if let Some((drawing, lease)) = drawings().get(&key) {
        return Some((drawing, key, lease));
    }
    match location {
        Location::Memory(_, bytes) => {
            let (drawing, lease) = parsed(key.clone(), bytes);
            Some((drawing, key, lease))
        }
        _ => None,
    }
}

/// Checks an unbundled SVG file against `current_source` on the dedicated stat
/// thread; resolves to `Some((drawing, lease))` only when the file changed.
pub(crate) fn revalidate(
    location: Location,
    context: Context,
    current_source: String,
) -> Option<impl Future<Output = Option<(Arc<Drawing>, Lease)>>> {
    let Location::File(path) = location else {
        return None;
    };
    if context.bundled(&path) {
        return None;
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    let ticket = loader().check_file(
        path,
        context,
        current_source,
        Some(Box::new(move |source_key, bytes| {
            loader()
                .decode(Priority::Visible, move || {
                    if let Ok(bytes) = bytes {
                        let shown = drawings()
                            .get(&source_key)
                            .unwrap_or_else(|| parsed(source_key, &bytes));
                        let _ = tx.send(shown);
                    }
                })
                .detach();
        })),
    );
    Some(async move {
        let _ticket = ticket;
        rx.await.ok()
    })
}

struct DrawingRead {
    tx: Option<tokio::sync::oneshot::Sender<(Arc<Drawing>, Lease)>>,
}

impl ReadHandler for DrawingRead {
    fn has_cached_check(&self) -> bool {
        true
    }

    fn cached(&mut self, source_key: &str) -> Option<Box<dyn FnOnce() + Send>> {
        let key = source_key.to_owned();
        let hit = drawings().get(&key)?;
        let tx = self.tx.take()?;
        Some(Box::new(move || {
            let _ = tx.send(hit);
        }))
    }

    fn finish(mut self: Box<Self>, source_key: String, bytes: Result<ImageData, String>) {
        let Some(tx) = self.tx.take() else {
            return;
        };
        loader()
            .decode(Priority::Visible, move || {
                let shown = match bytes {
                    // Another element may have parsed it meanwhile.
                    Ok(bytes) => drawings()
                        .get(&source_key)
                        .unwrap_or_else(|| parsed(source_key, &bytes)),
                    Err(e) => {
                        log::warn!("svg: {e}");
                        (Arc::default(), Lease::none())
                    }
                };
                let _ = tx.send(shown);
            })
            .detach();
    }
}

/// Loads the drawing of `location` through `context` (its bytes through the
/// shared loader, parsed on a decode thread); dropping the future gives up
/// the load. One that fails draws nothing.
pub(crate) fn load(
    location: Location,
    context: Context,
) -> impl Future<Output = (Arc<Drawing>, Lease)> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let ticket = loader().read_keyed(
        location,
        &context,
        Priority::Visible,
        None,
        Box::new(DrawingRead { tx: Some(tx) }),
    );
    async move {
        let _ticket = ticket;
        rx.await.unwrap_or_else(|_| (Arc::default(), Lease::none()))
    }
}

/// Parses `bytes` and keeps the drawing as `key`'s.
fn parsed(key: String, bytes: &ImageData) -> (Arc<Drawing>, Lease) {
    let drawing = std::str::from_utf8(bytes)
        .map_err(|_| super::Error::Invalid("not UTF-8 text".into()))
        .and_then(super::drawing);
    let drawing = Arc::new(drawing.unwrap_or_else(|e| {
        log::warn!("svg: {e}");
        Drawing::default()
    }));
    // Kept before its stamp is claimed: an eviction in between would drop the
    // stamp of a drawing nobody holds yet.
    let lease = drawings().insert(key.clone(), drawing.clone(), cost(&drawing));
    if !loader().claim_current_file_source(&key) {
        drawings().retire_where(|k| *k == key);
    }
    (drawing, lease)
}

/// What a drawing costs in heap bytes: its canvas operations plus each
/// distinct `Arc<[PathOp]>`, `Arc<[Points]>`, and `Arc<CanvasGradient>`
/// allocation it retains.
pub(super) fn cost(drawing: &Drawing) -> usize {
    use rustc_hash::FxHashSet;

    use crate::{
        canvas::{CanvasGradient, CanvasOp, Paint, Path, PathOp, ViewPaint},
        geometry::Percentage,
        style::Color,
    };

    let mut seen_paths = FxHashSet::default();
    let mut seen_gradients = FxHashSet::default();
    let mut path_bytes: usize = 0;
    let mut dash_bytes: usize = 0;
    let mut gradient_bytes: usize = 0;
    let mut count_path = |path: &Path| {
        if seen_paths.insert(Arc::as_ptr(path) as *const () as usize) {
            path_bytes =
                path_bytes.saturating_add(path.len().saturating_mul(std::mem::size_of::<PathOp>()));
        }
    };
    for op in &drawing.ops {
        match op {
            CanvasOp::Fill(Some(p), _) | CanvasOp::Stroke(Some(p)) | CanvasOp::Clip(Some(p), _) => {
                count_path(p);
            }
            CanvasOp::LineDash(d) => {
                dash_bytes = dash_bytes.saturating_add(
                    d.len()
                        .saturating_mul(std::mem::size_of::<crate::geometry::Points>()),
                );
            }
            CanvasOp::FillStyle(Paint::Gradient(g)) | CanvasOp::StrokeStyle(Paint::Gradient(g))
                if seen_gradients.insert(Arc::as_ptr(g) as usize) =>
            {
                gradient_bytes = gradient_bytes
                    .saturating_add(std::mem::size_of::<CanvasGradient>())
                    .saturating_add(
                        g.stops
                            .capacity()
                            .saturating_mul(std::mem::size_of::<(Percentage, Color)>()),
                    );
            }
            _ => {}
        }
    }
    256usize
        .saturating_add(
            drawing
                .ops
                .capacity()
                .saturating_mul(std::mem::size_of::<CanvasOp>()),
        )
        .saturating_add(
            drawing
                .view_paints
                .capacity()
                .saturating_mul(std::mem::size_of::<(u32, ViewPaint)>()),
        )
        .saturating_add(path_bytes)
        .saturating_add(dash_bytes)
        .saturating_add(gradient_bytes)
}
