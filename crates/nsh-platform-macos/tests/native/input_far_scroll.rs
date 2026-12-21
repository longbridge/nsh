//! Regression check for nsh#7123: an idle field rides its scroll view's
//! layer transform while the offset moves, and AppKit draws a view only
//! within its visible rectangle, which follows the bounds committed when
//! the scroll rests. A field that was out of that rectangle (made below
//! the fold, or scrolled out and committed there) showed an empty box
//! when the transform brought it back, until the commit. The window
//! server's picture is checked, as the screen shows it.
//!
//! ```sh
//! NSH_INPUT_FAR_SCROLL_CHECK_ONLY=1 cargo test -p nsh-platform-macos --test native -- --ignored
//! ```

use std::time::{Duration, Instant};

use nsh_base::input;
use nsh_core::prelude::*;
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained},
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSBackingStoreType, NSEvent, NSScreen, NSView, NSWindow,
        NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSRect, NSSize, NSString},
};
use objc2_core_foundation::{CFArray, CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextGetData, CGColorSpace, CGContext, CGEvent, CGEventField,
    CGImage, CGImageAlphaInfo, CGImageByteOrderInfo, CGScrollEventUnit,
};

const SIZE: (f64, f64) = (400.0, 300.0);

/// A field's height.
const FIELD: f32 = 40.0;
/// The room between the two fields.
const GAP: f32 = 300.0;

#[component]
fn Page() -> impl IntoElement {
    let field = |id: &str| {
        input()
            .test_id(id)
            .default_value("████████████")
            .text_size(px(20.0))
            .text_color(rgb(0xff0000))
            .h(px(FIELD))
            .mx(px(20.0))
    };
    scroll()
        .flex_1()
        .child(field("top"))
        .child(view().h(px(GAP)))
        .child(field("below"))
        .child(view().h(px(2000.0)))
}

/// Runs the app's events for `ms`.
fn pump(ms: u64) {
    let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
    let deadline = Instant::now() + Duration::from_millis(ms);
    // SAFETY: AppKit's immutable default run-loop mode.
    let mode = unsafe { objc2_foundation::NSDefaultRunLoopMode };
    while Instant::now() < deadline {
        if let Some(e) = app.nextEventMatchingMask_untilDate_inMode_dequeue(
            objc2_app_kit::NSEventMask::Any,
            Some(&NSDate::dateWithTimeIntervalSinceNow(0.005)),
            mode,
            true,
        ) {
            app.sendEvent(&e);
        }
        app.updateWindows();
    }
}

/// Runs the app until `done` holds, for at most five seconds.
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "{what} never happened");
        pump(10);
    }
}

fn find(view: &NSView, matches: &dyn Fn(&NSView) -> bool) -> Option<Retained<NSView>> {
    if matches(view) {
        return Some(view.retain());
    }
    view.subviews().iter().find_map(|c| find(&c, matches))
}

fn view_with_id(root: &NSView, id: &str) -> Option<Retained<NSView>> {
    find(root, &|v| {
        v.accessibilityIdentifier()
            .is_some_and(|value| value.to_string() == id)
    })
}

/// The largest sublayer translation (y) of the layers under `view`: how
/// far the scroll offset is ahead of the committed bounds.
fn layer_shift(view: &NSView) -> f64 {
    let own = view
        .layer()
        .map_or(0.0, |l| l.sublayerTransform().m42.abs());
    view.subviews()
        .iter()
        .map(|c| layer_shift(&c))
        .fold(own, f64::max)
}

/// Where `view` is drawn in the window's content, from its top left,
/// through the layer tree (AppKit's conversions do not see layer
/// transforms).
fn drawn(window: &NSWindow, view: &NSView) -> NSRect {
    let content = window.contentView().unwrap();
    let layer = view.layer().expect("a layer-backed view");
    let r = layer.convertRect_toLayer(view.bounds(), content.layer().as_deref());
    if content.isFlipped() {
        r
    } else {
        let h = content.frame().size.height;
        NSRect::new(
            NSPoint::new(r.origin.x, h - r.origin.y - r.size.height),
            r.size,
        )
    }
}

/// A trackpad scroll event of `dy` points in `phase` at the window's
/// middle, handed to the window directly.
fn wheel(dy: i32, phase: i64, at: f64) -> Retained<NSEvent> {
    let event =
        CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 2, -dy, 0, 0).unwrap();
    let main_height = NSScreen::screens(MainThreadMarker::new().unwrap())
        .firstObject()
        .map_or(0.0, |s| s.frame().size.height);
    // Handed to the window, the event's screen point is its window point.
    CGEvent::set_location(
        Some(&event),
        CGPoint::new(SIZE.0 / 2.0, main_height - SIZE.1 / 2.0),
    );
    CGEvent::set_integer_value_field(
        Some(&event),
        CGEventField::ScrollWheelEventScrollPhase,
        phase,
    );
    CGEvent::set_timestamp(Some(&event), (at * 1e9) as u64);
    NSEvent::eventWithCGEvent(&event).unwrap()
}

/// `CGWindowListCreateImageFromArray`: deprecated and missing from the
/// SDK's headers since macOS 15, still exported, so looked up at run time.
type CreateImageFromArray = unsafe extern "C" fn(CGRect, *const CFArray, u32) -> *mut CGImage;

/// `kCGWindowImageNominalResolution`: one pixel per point.
const NOMINAL_RESOLUTION: u32 = 1 << 4;

/// How many red pixels each row of the window's content shows on screen,
/// from the top: the window server's picture of the window. Rendering the
/// layer tree in process could draw what the screen never got.
fn red_rows(window: &NSWindow) -> Vec<usize> {
    // SAFETY: `dlsym` with `RTLD_DEFAULT` and a NUL-terminated name only
    // looks the symbol up.
    let symbol = unsafe {
        libc::dlsym(
            libc::RTLD_DEFAULT,
            c"CGWindowListCreateImageFromArray".as_ptr(),
        )
    };
    assert!(
        !symbol.is_null(),
        "CGWindowListCreateImageFromArray is missing"
    );
    // SAFETY: the symbol is CoreGraphics' function of this signature.
    let create: CreateImageFromArray = unsafe { std::mem::transmute(symbol) };
    let content = window.contentView().unwrap();
    let primary = NSScreen::screens(MainThreadMarker::new().unwrap())
        .firstObject()
        .unwrap()
        .frame();
    let frame = window.convertRectToScreen(content.convertRect_toView(content.bounds(), None));
    // Screen coordinates from the primary screen's top left, as the window
    // server's.
    let rect = CGRect::new(
        CGPoint::new(
            frame.origin.x,
            primary.size.height - frame.origin.y - frame.size.height,
        ),
        CGSize::new(frame.size.width, frame.size.height),
    );
    let mut ids = [window.windowNumber() as usize as *const std::ffi::c_void];
    // SAFETY: an array of window numbers as its values (no callbacks to
    // retain them), copied by the call while `ids` lives.
    let array = unsafe { CFArray::new(None, ids.as_mut_ptr(), 1, std::ptr::null()) }.unwrap();
    // SAFETY: a rectangle, an array of window numbers and image options,
    // as the function takes them; it returns a +1 image or null.
    let image = unsafe { create(rect, &*array, NOMINAL_RESOLUTION) };
    let image = std::ptr::NonNull::new(image)
        .expect("the window server gave no picture (the check needs a desktop session)");
    // SAFETY: the function returns an image the caller owns.
    let image = unsafe { CFRetained::from_raw(image) };
    let (w, h) = (SIZE.0 as usize, SIZE.1 as usize);
    let space = CGColorSpace::new_device_rgb().unwrap();
    // SAFETY: Core Graphics allocates and owns the pixel buffer while read.
    unsafe {
        let cx = CGBitmapContextCreate(
            std::ptr::null_mut(),
            w,
            h,
            8,
            w * 4,
            Some(&space),
            CGImageAlphaInfo::PremultipliedLast.0 | CGImageByteOrderInfo::Order32Big.0,
        )
        .unwrap();
        CGContext::draw_image(
            Some(&cx),
            CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(SIZE.0, SIZE.1)),
            Some(&image),
        );
        let data =
            std::slice::from_raw_parts(CGBitmapContextGetData(Some(&cx)).cast::<u8>(), w * h * 4);
        data.chunks(w * 4)
            .map(|row| {
                row.chunks(4)
                    .filter(|p| p[0] > 200 && p[1] < 60 && p[2] < 60)
                    .count()
            })
            .collect()
    }
}

/// How many red pixels show within `rect`'s rows, and how many of its
/// rows show.
fn red_in(rows: &[usize], rect: NSRect) -> (usize, usize) {
    let top = rect.origin.y.max(0.0) as usize;
    let bottom = ((rect.origin.y + rect.size.height).min(SIZE.1)).max(0.0) as usize;
    let rows = rows.get(top..bottom).unwrap_or(&[]);
    (rows.iter().sum(), rows.len())
}

/// Whether input `id` shows its text while the scroll offset is only the
/// layer's; what is wrong otherwise.
fn shows(window: &NSWindow, root: &NSView, id: &str) -> Option<String> {
    pump(60);
    let shift = layer_shift(root);
    let rect = drawn(window, &view_with_id(root, id).unwrap());
    let (red, rows) = red_in(&red_rows(window), rect);
    println!(
        "input far scroll: {id} at {:.0}, {rows} rows shown, {red} red pixels, layer shift {shift}",
        rect.origin.y
    );
    if shift < 1.0 {
        Some(format!("{id}: the scroll moved the bounds, not the layer"))
    } else if rows < FIELD as usize {
        Some(format!("{id}: the scroll did not bring it into view"))
    } else if red == 0 {
        Some(format!(
            "{id}: scrolled into view under the layer transform, it shows no text"
        ))
    } else {
        None
    }
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().expect("the checks run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.finishLaunching();
    // SAFETY: The window is created on the process main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(200.0, 200.0), NSSize::new(SIZE.0, SIZE.1)),
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: This scope retains the window until after it closes.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str("NSH input far scroll regression"));
    let surface = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (SIZE.0 as i32, SIZE.1 as i32),
            ..Default::default()
        },
    );
    window.setContentView(Some(&surface.view()));
    surface.load(platform::App::Rust(platform::Root::of::<Page>()));
    window.makeKeyAndOrderFront(None);
    app.activate();
    let root = surface.view();
    let mut failures = Vec::new();
    until("the inputs", || view_with_id(&root, "below").is_some());
    pump(500);

    let mut t = objc2_foundation::NSProcessInfo::processInfo().systemUptime();
    let mut send = |dy: i32, phase: i64| {
        t += 0.016;
        window.sendEvent(&wheel(dy, phase, t));
        pump(16);
    };
    let steps = ((GAP + FIELD) / 40.0) as usize;

    // 1. A field made below the fold, outside the visible rectangle AppKit
    //    had at the last commit, shows its text as soon as the transform
    //    brings it into view.
    send(0, 1);
    for _ in 0..steps {
        send(40, 2);
    }
    failures.extend(shows(&window, &root, "below"));

    // 2. The top field, drawn, then committed out of view, shows its text
    //    again as soon as the transform brings it back.
    pump(200);
    send(0, 4);
    until("the bounds commit", || layer_shift(&root) < 0.5);
    pump(200);
    send(0, 1);
    for _ in 0..steps {
        send(-40, 2);
    }
    failures.extend(shows(&window, &root, "top"));
    send(0, 4);
    pump(200);

    window.close();
    if failures.is_empty() {
        println!("input far scroll: ok");
    } else {
        for f in &failures {
            eprintln!("input far scroll: {f}");
        }
        panic!("input far scroll: {} failure(s)", failures.len());
    }
}
