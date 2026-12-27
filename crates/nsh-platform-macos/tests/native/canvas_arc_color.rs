//! A canvas that paints often draws on Core Animation's threads, and a
//! picture in one color painted there as a whole is kept as coverage and that
//! color. An arc keeps its full coverage there whatever its color (#8597: the
//! coverage of an arc with butt caps was the color's red). What the window
//! server composites is read from the layer's surface: a picture of the
//! layer made in process is drawn anew.

use std::{
    cell::Cell,
    ptr::NonNull,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
    time::{Duration, Instant},
};

use nsh_core::{
    Color,
    canvas::LineCap,
    element::{CanvasArg, Painter, Radians},
    geometry::{Bounds, point, size},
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
use objc2_core_foundation::{CFArray, CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGImage;
use objc2_io_surface::{IOSurfaceLockOptions, IOSurfaceRef};
use objc2_quartz_core::CALayer;

static COLOR: AtomicU32 = AtomicU32::new(0);
/// Whether the angles animate now; then, whether they are plain numbers.
static ANIMATES: AtomicBool = AtomicBool::new(true);
static PLAIN: AtomicBool = AtomicBool::new(false);

/// What each canvas strokes, by its test ID: those with an animated angle
/// first.
const SHAPES: [&str; 14] = [
    "butt", "edge", "path", "round", "ellipse", "constant", "line", "gray", "hidden", "cleared",
    "clipped", "closed", "led", "empty",
];
const ANIMATED: usize = 4;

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
        // Reaches every edge: its frames redraw all of the canvas.
        "edge" => p.begin_path().arc(40.0, 40.0, 36.0, 0.0, end()).stroke(),
        "closed" => p
            .begin_path()
            .arc(40.0, 40.0, 32.0, 0.0, end())
            .close_path()
            .stroke(),
        "led" => p
            .begin_path()
            .move_to(72.0, 40.0)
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
        _ => {
            let p = p.begin_path().arc(40.0, 40.0, 32.0, 0.0, end()).stroke();
            // With more, in another color, seen or not.
            let red = rgb(0xe04020);
            let (at, side) = (point(px(30.0), px(30.0)), size(px(10.0), px(10.0)));
            match shape {
                "gray" => p
                    .stroke_color(rgb(0x808080))
                    .begin_path()
                    .arc(40.0, 40.0, 20.0, 0.0, 4.0)
                    .stroke(),
                "empty" => p.fill_color(red).begin_path().close_path().fill(),
                "hidden" => p
                    .fill_color(rgba(0xe0402000))
                    .fill_rect(30.0, 30.0, 10.0, 10.0)
                    .fill_color(red),
                "cleared" => p
                    .fill_color(red)
                    .fill_rect(30.0, 30.0, 10.0, 10.0)
                    .clear_rect(Bounds::new(at, side)),
                "clipped" => p
                    .begin_path()
                    .rect(Bounds::new(point(px(0.0), px(0.0)), side))
                    .clip()
                    .fill_color(red)
                    .fill_rect(30.0, 30.0, 10.0, 10.0),
                _ => p,
            }
        }
    }
}

#[component]
fn Scene() -> impl IntoElement {
    // While the angle animates, its frames draw again a part of the picture;
    // after, every tick is a new drawing, painted as a whole. Both paint
    // often.
    let tick = signal(0u32);
    let end = animated_value(1.0);
    let turn = end;
    let (n, color) = (Cell::new(0u32), Cell::new(0u32));
    set_interval(Duration::from_millis(8), move || {
        n.set(n.get() + 1);
        turn.set(1.0 + 3.0 * (n.get() % 60) as f32 / 60.0);
        let now = COLOR.load(Ordering::SeqCst);
        if color.replace(now) != now || !ANIMATES.load(Ordering::SeqCst) {
            tick.set(n.get());
        }
    });
    view().size_full().flex_row().children(SHAPES.map(|shape| {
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

/// `window` as the window server composites it. On a locked screen, Core
/// Animation's threads draw in software until a picture like this one is
/// taken; where the window is seen they draw on the GPU, as this checks.
fn picture(window: &NSWindow) -> Option<CFRetained<CGImage>> {
    type Create = unsafe extern "C" fn(CGRect, *const CFArray, u32) -> *mut CGImage;
    // SAFETY: looks a symbol up.
    let symbol = unsafe {
        libc::dlsym(
            libc::RTLD_DEFAULT,
            c"CGWindowListCreateImageFromArray".as_ptr(),
        )
    };
    if symbol.is_null() {
        return None;
    }
    // SAFETY: CoreGraphics' function of this signature.
    let create: Create = unsafe { std::mem::transmute(symbol) };
    let mut ids = [window.windowNumber() as usize as *const std::ffi::c_void];
    // SAFETY: the array holds a window number as its value (as the function
    // takes it), so it gets no callbacks to retain it.
    let array = unsafe { CFArray::new(None, ids.as_mut_ptr(), 1, std::ptr::null()) }?;
    // SAFETY: the null rectangle (the window's own bounds), the array and no
    // options; it returns a +1 image or null.
    unsafe {
        let null = CGRect::new(
            CGPoint::new(f64::INFINITY, f64::INFINITY),
            CGSize::new(0.0, 0.0),
        );
        NonNull::new(create(null, &*array, 0)).map(|image| CFRetained::from_raw(image))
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
            NSRect::new(NSPoint::new(120.0, 120.0), NSSize::new(1120.0, 80.0)),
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
            size: (1120, 80),
            ..Default::default()
        },
    );
    window.setContentView(Some(&app.view()));
    window.orderFront(None);
    COLOR.store(0x20a040, Ordering::SeqCst);
    app.load(platform::App::Rust(platform::Root::of::<Scene>()));
    spin(Duration::from_millis(200));
    let _picture = picture(&window);

    let (mut wrong, mut kept) = (Vec::new(), 0);
    for (phase, shapes) in [
        ("animated", &SHAPES[..ANIMATED]),
        ("drawn anew", &SHAPES[..]),
        ("plain", &SHAPES[..]),
    ] {
        ANIMATES.store(phase == "animated", Ordering::SeqCst);
        PLAIN.store(phase == "plain", Ordering::SeqCst);
        for color in [0x20a040, 0x2040c0, 0x171717, 0xe5e5e5, 0xff4020] {
            COLOR.store(color, Ordering::SeqCst);
            // The pictures of the color before are gone.
            spin(Duration::from_millis(300));
            for &shape in shapes {
                let end = Instant::now() + Duration::from_secs(5);
                // The most of a few reads: one taken while the picture is
                // drawn again can hold nothing yet.
                let (mut bytes, mut most, mut reads) = (0, 0, 0);
                while reads < 20 && bytes <= 2 && most < 255 {
                    let shown = find(&app.view(), shape)
                        .and_then(|v| content(&v))
                        .and_then(|l| coverage(&l));
                    if let Some((b, m)) = shown {
                        (bytes, most, reads) = (b, most.max(m), reads + 1);
                    } else if Instant::now() >= end {
                        // Too slow a machine for ten paints a second, or
                        // one that draws every layer at once.
                        println!(
                            "canvas_arc_color: not checked: {shape} {phase} is not drawn on \
                             Core Animation's threads here"
                        );
                        app.stop();
                        window.close();
                        return;
                    }
                    spin(Duration::from_millis(5));
                }
                // More bytes hold colors, which are right.
                kept += usize::from(bytes <= 2);
                if bytes <= 2 && most != 255 {
                    wrong.push(format!("{shape} #{color:06x} {phase}: {most}"));
                }
            }
        }
    }
    println!("canvas_arc_color: {kept} pictures were kept as coverage");
    app.stop();
    window.close();
    assert!(wrong.is_empty(), "coverage below 255: {wrong:#?}");
    if kept == 0 {
        println!("canvas_arc_color: not checked: every picture is kept in colors here");
        return;
    }
    println!("canvas_arc_color: arcs keep their coverage in every color");
}
