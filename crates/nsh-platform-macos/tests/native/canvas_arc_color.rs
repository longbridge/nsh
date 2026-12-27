//! A canvas that paints often draws on Core Animation's threads, and a
//! picture in one color painted there as a whole is kept as coverage and that
//! color. An arc keeps its full coverage there whatever its color (#8597: the
//! coverage of an arc with butt caps was the color's red). What the window
//! server composites is read from the layer's surface: a picture of the
//! layer made in process is drawn anew.

use std::{
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
    time::{Duration, Instant},
};

use nsh_core::{
    Color,
    canvas::LineCap,
    element::{CanvasArg, Painter, Radians},
    geometry::{point, size},
    prelude::*,
};
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, Message, msg_send, rc::Retained},
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize, NSString},
};
use objc2_io_surface::{IOSurfaceLockOptions, IOSurfaceRef};
use objc2_quartz_core::CALayer;

static COLOR: AtomicU32 = AtomicU32::new(0);
/// Whether the animated angles are plain numbers now.
static PLAIN: AtomicBool = AtomicBool::new(false);

/// How many ticks animate the angle.
const ANIMATED: u32 = 60;

/// What each canvas strokes, by its test ID.
const SHAPES: [&str; 6] = ["butt", "path", "ellipse", "round", "constant", "line"];

/// `width`: near 8, another one each time (the same drawing is not painted
/// again).
fn stroke(shape: &str, width: f32, color: Color, end: &AnimatedValue) -> Painter {
    let end = || -> CanvasArg {
        if PLAIN.load(Ordering::SeqCst) || shape == "constant" {
            4.0.into()
        } else {
            end.into()
        }
    };
    let p = Painter::new().line_width(width).stroke_color(color);
    match shape {
        "round" => p
            .line_cap(LineCap::Round)
            .begin_path()
            .arc(40.0, 40.0, 32.0, 0.0, end())
            .stroke(),
        // Turned and scaled, with an end before its start.
        "path" => p
            .translate(40.0, 40.0)
            .rotate(0.7)
            .scale(2.0, 2.0)
            .line_width(width / 2.0)
            .begin_path()
            .arc_counterclockwise(0.0, 0.0, 16.0, 1.0, end())
            .stroke(),
        "ellipse" => p
            .begin_path()
            .ellipse(
                point(px(40.0), px(40.0)),
                size(px(32.0), px(32.0)),
                Radians(0.0),
                Radians(0.0),
                Radians(4.0),
                false,
            )
            .stroke(),
        "line" => p
            .begin_path()
            .move_to(8.0, 40.0)
            .line_to(72.0, 40.0)
            .stroke(),
        _ => p.begin_path().arc(40.0, 40.0, 32.0, 0.0, end()).stroke(),
    }
}

#[component]
fn Scene() -> impl IntoElement {
    // First the angle animates, which draws again only a part of a picture
    // in colors; then every tick is a new drawing, painted as a whole. Both
    // paint often.
    let tick = signal(0u32);
    let end = animated_value(0.0);
    let turn = end.clone();
    let mut n = 0;
    set_interval(Duration::from_millis(8), move || {
        n += 1;
        if n <= ANIMATED {
            turn.set(4.0 * n as f32 / ANIMATED as f32);
        } else {
            tick.set(n);
        }
    });
    view().size_full().flex_row().children(SHAPES.map(|shape| {
        let end = end.clone();
        canvas(move || {
            let width = 8.0 + (tick.get() % 2) as f32 * 0.01;
            stroke(shape, width, rgb(COLOR.load(Ordering::SeqCst)).into(), &end)
        })
        .test_id(shape)
        .w(px(80.0))
        .h(px(80.0))
    }))
}

fn find(view: &NSView, id: &str) -> Option<Retained<NSView>> {
    if view
        .accessibilityIdentifier()
        .is_some_and(|v| v.to_string() == id)
    {
        return Some(view.retain());
    }
    view.subviews().iter().find_map(|v| find(&v, id))
}

fn content(view: &NSView) -> Option<Retained<CALayer>> {
    // SAFETY: the main thread owns the layer tree.
    let sublayers = unsafe { view.layer()?.sublayers() }?;
    sublayers.iter().find(|l| l.delegate().is_some())
}

/// The bytes a pixel takes in the surface `layer` shows, and the largest
/// coverage in it; `None` while it shows none (drawn on the main thread).
fn coverage(layer: &CALayer) -> Option<(usize, u8)> {
    if !layer.drawsAsynchronously() {
        return None;
    }
    // Core Animation's backing store names the surfaces it holds only in its
    // description, the one it shows first.
    // SAFETY: reading the layer's contents; every object has a description.
    let store: Retained<NSString> = unsafe { msg_send![&layer.contents()?, description] };
    let store = store.to_string();
    let (_, shown) = store.split_once('(')?;
    let id = shown.strip_prefix("surface 0x")?.split(' ').next()?;
    let surface = IOSurfaceRef::lookup(u32::from_str_radix(id, 16).ok()?)?;
    // SAFETY: locked while its bytes, within its size, are read.
    unsafe {
        surface.lock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut());
        let bytes = surface.bytes_per_element();
        // Coverage or gray and alpha: the last byte. Others hold more than
        // one color and are not what this checks.
        let mut most = 0;
        for y in 0..surface.height() {
            let row = surface
                .base_address()
                .as_ptr()
                .cast::<u8>()
                .add(y * surface.bytes_per_row());
            for x in 0..surface.width() {
                most = most.max(*row.add(x * bytes + bytes - 1));
            }
        }
        surface.unlock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut());
        Some((bytes, most))
    }
}

fn spin(time: Duration) {
    NSRunLoop::currentRunLoop()
        .runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(time.as_secs_f64()));
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    NSApplication::sharedApplication(mtm).finishLaunching();
    // SAFETY: main-thread creation; retained until after close.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(120.0, 120.0), NSSize::new(480.0, 80.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: the retained window is closed explicitly below.
    unsafe { window.setReleasedWhenClosed(false) };
    let app = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (480, 80),
            ..Default::default()
        },
    );
    window.setContentView(Some(&app.view()));
    window.orderFront(None);
    COLOR.store(0x20a040, Ordering::SeqCst);
    app.load(platform::App::Rust(platform::Root::of::<Scene>()));

    let mut wrong = Vec::new();
    for plain in [false, true] {
        PLAIN.store(plain, Ordering::SeqCst);
        for color in [0x20a040, 0x2040c0, 0x171717, 0xe5e5e5] {
            COLOR.store(color, Ordering::SeqCst);
            // The pictures of the color before are gone.
            spin(Duration::from_millis(300));
            for shape in SHAPES {
                let end = Instant::now() + Duration::from_secs(5);
                let (bytes, most) = loop {
                    let shown = find(&app.view(), shape)
                        .and_then(|v| content(&v))
                        .and_then(|l| coverage(&l));
                    if let Some(shown) = shown {
                        break shown;
                    }
                    assert!(
                        Instant::now() < end,
                        "{shape}: never drawn on Core Animation's threads"
                    );
                    spin(Duration::from_millis(5));
                };
                if bytes != 1 {
                    println!("canvas_arc_color: {shape} is kept in {bytes} bytes a pixel");
                }
                if bytes <= 2 && most != 255 {
                    wrong.push(format!("{shape} #{color:06x} plain {plain}: {most}"));
                }
            }
        }
    }
    app.stop();
    window.close();
    assert!(wrong.is_empty(), "coverage below 255: {wrong:#?}");
    println!("canvas_arc_color: arcs keep their coverage in every color");
}
