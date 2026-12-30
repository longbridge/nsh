//! Views GSK composites offscreen (a faded group, a mask, a filter) and what
//! moving does to them.
//!
//! GSK draws such a view into a texture at the place it has in that frame and
//! keeps the texture for as long as the view's node lives. Drawn while an
//! animation holds it between two pixels, the view stays resampled across
//! both, blurred, once it came to rest. A view back on the pixel grid is drawn
//! anew ([`settle`]).

use std::cell::{Cell, RefCell};

use gtk4::{glib, graphene, prelude::*};

use crate::view::NshView;

/// How far off the grid, in device pixels, still counts as on it: what adding
/// up the transforms of its ancestors leaves of a whole number.
const ON_GRID: f32 = 0.02;

/// What a view keeps of being composited.
#[derive(Debug, Default)]
pub(crate) struct Composited {
    /// It is in [`VIEWS`].
    listed: Cell<bool>,
    /// It was drawn composited the last time it was drawn: one whose fade is
    /// over leaves [`VIEWS`].
    now: Cell<bool>,
    /// It has been between two pixels since it was last drawn.
    off_grid: Cell<bool>,
}

impl Composited {
    /// The view is being drawn anew, not composited until [`drawn`] says so.
    pub(crate) fn over(&self) {
        self.now.set(false);
    }
}

thread_local! {
    static VIEWS: RefCell<Vec<glib::WeakRef<NshView>>> = const { RefCell::new(Vec::new()) };
    /// [`crate::view::allocations`] when [`settle`] last looked.
    static SEEN: Cell<u64> = const { Cell::new(0) };
}

/// `view` is being drawn, composited offscreen.
pub(crate) fn drawn(view: &NshView) {
    let state = view.composited();
    state.now.set(true);
    state.off_grid.set(!on_grid(view));
    if !state.listed.replace(true) {
        VIEWS.with_borrow_mut(|views| views.push(view.downgrade()));
    }
}

/// Redraws the views that came to rest on the pixel grid since they were
/// drawn off it (called every frame, after layout).
pub(crate) fn settle() {
    let allocations = crate::view::allocations();
    if SEEN.replace(allocations) == allocations {
        return;
    }
    VIEWS.with_borrow_mut(|views| {
        views.retain(|view| {
            let Some(view) = view.upgrade() else {
                return false;
            };
            let state = view.composited();
            if !state.now.get() {
                state.listed.set(false);
                return false;
            }
            if view.is_mapped() {
                let off_grid = &state.off_grid;
                if !on_grid(&view) {
                    off_grid.set(true);
                } else if off_grid.take() {
                    view.queue_draw();
                }
            }
            true
        });
    });
}

/// Whether `view`'s origin is on a device pixel of its window.
fn on_grid(view: &NshView) -> bool {
    let Some(at) = view
        .native()
        .and_then(|native| view.compute_point(&native, &graphene::Point::zero()))
    else {
        return true;
    };
    let scale = crate::view::drawing_scale(view);
    [at.x(), at.y()].iter().all(|v| {
        let v = v * scale;
        (v - v.round()).abs() <= ON_GRID
    })
}

#[cfg(test)]
mod tests {
    use gtk4::{self as gtk, gdk};
    use nsh_core::{Color, MountItem, ROOT_ID, Transform, TransformKind, ViewKind};

    use super::*;

    #[test]
    fn a_faded_view_is_sharp_once_an_animation_leaves_it_on_the_pixel_grid() {
        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            surface.root.state_mut().frame = crate::gtk_test::frame(0.0, 0.0, 200.0, 200.0);
            let (mover, faded) = (9101, 9102);
            for (id, parent, frame) in [
                (mover, ROOT_ID, (0.0, 0.0, 100.0, 100.0)),
                (faded, mover, (20.0, 20.0, 40.0, 40.0)),
            ] {
                crate::gtk_test::apply(
                    &surface,
                    &[
                        MountItem::Create {
                            id,
                            kind: ViewKind::View,
                        },
                        MountItem::Insert {
                            parent,
                            child: id,
                            before: None,
                        },
                        MountItem::Frame {
                            id,
                            frame: crate::gtk_test::frame(frame.0, frame.1, frame.2, frame.3),
                        },
                    ],
                );
            }
            let mover = crate::gtk_test::view(&surface, mover);
            let faded = crate::gtk_test::view(&surface, faded);
            {
                let mut state = faded.state_mut();
                state.style.background_color = Color(0x0000_00ff);
                state.style.opacity = 0.5;
            }
            let at = |x: f32| {
                let mut transform = Transform::default();
                transform.push(TransformKind::TranslateX, x);
                mover.state_mut().style.transform = transform;
                mover.moved();
            };
            at(0.5);
            let window = gtk::Window::new();
            window.set_default_size(200, 200);
            window.set_child(Some(&surface.root));
            crate::surface::reveal_on_frames(window.upcast_ref());
            window.present();
            assert!(crate::gtk_test::wait_until(
                || faded.is_mapped() && faded.width() > 0
            ));
            let scale = window.scale_factor();
            // What the window's renderer shows of the faded view's left edge,
            // drawn from the nodes GTK keeps.
            let edge = || {
                let drawing = gtk::Snapshot::new();
                drawing.scale(scale as f32, scale as f32);
                gtk::WidgetPaintable::new(Some(&surface.root))
                    .current_image()
                    .snapshot(&drawing, 200.0, 200.0);
                let bounds = graphene::Rect::new(0.0, 0.0, 100.0, 100.0);
                let texture = window
                    .renderer()
                    .unwrap()
                    .render_texture(drawing.to_node().unwrap(), Some(&bounds));
                let mut downloader = gdk::TextureDownloader::new(&texture);
                downloader.set_format(gdk::MemoryFormat::R8g8b8a8Premultiplied);
                let (pixels, stride) = downloader.download_bytes();
                let row = 40 * scale as usize;
                let from = 20 * scale as usize;
                [from - 1, from, from + 1].map(|x| pixels[row * stride + x * 4 + 3])
            };
            let frames = |count: usize| {
                let clock = window.frame_clock().unwrap();
                let from = clock.frame_counter();
                crate::gtk_test::wait_until(|| {
                    clock.request_phase(gdk::FrameClockPhase::PAINT);
                    clock.frame_counter() >= from + count as i64
                })
            };
            assert!(frames(2));
            edge();
            at(0.0);
            assert!(frames(2));
            let [outside, first, second] = edge();
            assert_eq!(outside, 0, "{first} {second}");
            assert_eq!(first, second);
            window.destroy();
        });
    }

    /// A window of `rows` views at half opacity in a view that moves by a
    /// transform (nodes from 9200).
    fn faded_rows(rows: u32) -> (std::rc::Rc<crate::surface::Surface>, gtk::Window) {
        let surface = crate::gtk_test::surface();
        surface.root.state_mut().frame = crate::gtk_test::frame(0.0, 0.0, 200.0, 200.0);
        let add = |id, parent, y: f32| {
            [
                MountItem::Create {
                    id,
                    kind: ViewKind::View,
                },
                MountItem::Insert {
                    parent,
                    child: id,
                    before: None,
                },
                MountItem::Frame {
                    id,
                    frame: crate::gtk_test::frame(0.0, y, 200.0, 200.0),
                },
            ]
        };
        crate::gtk_test::apply(&surface, &add(9200, ROOT_ID, 0.0));
        for row in 1..=rows {
            crate::gtk_test::apply(&surface, &add(9200 + row, 9200, 0.0));
            fade(&surface, row, 0.5);
        }
        let window = gtk::Window::new();
        window.set_default_size(200, 200);
        window.set_child(Some(&surface.root));
        crate::surface::reveal_on_frames(window.upcast_ref());
        window.present();
        assert!(crate::gtk_test::wait_until(|| listed() == rows as usize));
        (surface, window)
    }

    fn fade(surface: &crate::surface::Surface, row: u32, opacity: f32) {
        let view = crate::gtk_test::view(surface, 9200 + row);
        {
            let mut state = view.state_mut();
            state.style.background_color = Color(0x0000_00ff);
            state.style.opacity = opacity;
        }
        view.changed();
    }

    /// The rows of [`faded_rows`] that [`settle`] looks at.
    fn listed() -> usize {
        VIEWS.with_borrow(|views| {
            let rows = views.iter().filter_map(glib::WeakRef::upgrade);
            rows.filter(|view| view.id() > 9200).count()
        })
    }

    /// A view whose fade is over costs the frames that move it nothing more.
    #[test]
    fn a_view_no_longer_faded_is_not_looked_at() {
        crate::gtk_test::run(|| {
            let (surface, window) = faded_rows(3);
            fade(&surface, 2, 1.0);
            // It leaves on a frame that places something.
            assert!(crate::gtk_test::wait_until(|| {
                crate::gtk_test::view(&surface, 9200).moved();
                listed() == 2
            }));
            fade(&surface, 2, 0.5);
            assert!(crate::gtk_test::wait_until(|| listed() == 3), "faded again");
            window.destroy();
        });
    }

    /// What [`settle`] adds to a frame that moves many faded views.
    #[test]
    #[ignore = "a benchmark: run in release with --ignored --nocapture"]
    fn bench_a_frame_that_moves_faded_rows() {
        crate::gtk_test::run(|| {
            for rows in [20, 200, 1000] {
                let (_surface, window) = faded_rows(rows);
                let mut times: Vec<_> = (0..200)
                    .map(|_| {
                        SEEN.set(u64::MAX);
                        let started = std::time::Instant::now();
                        settle();
                        started.elapsed()
                    })
                    .collect();
                times.sort();
                println!("{rows} faded rows: {:?}", times[times.len() / 2]);
                window.destroy();
            }
        });
    }
}
