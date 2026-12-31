//! What showing a page-sized opaque [`ImageSrc::rgba`] picture costs the
//! main thread, as a document viewer does for each page that scrolls into
//! view, and what the pictures shown at once keep in memory.
//!
//! ```sh
//! NSH_RGBA_PAGES_BENCH=40 cargo test --release -p nsh-platform-macos \
//!     --test native -- --ignored
//! ```
//!
//! prints the main thread's CPU time per page, the longest turn of its run
//! loop, the time from a new source to its page on screen, and the process's
//! footprint with [`HELD`] pages on screen.
//!
//! `NSH_RGBA_PAGES_BENCH_FILTER=1` inverts the pages, as a viewer's dark mode
//! does. `NSH_RGBA_PAGES_BENCH_BUFFERS` is `shared` (every page over one
//! buffer, the default), `dropped` (a buffer for each page, which the app
//! hands over) or `kept` (the app keeps those of the pages on screen too).

use std::{
    cell::RefCell,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use nsh_core::{element::ImageSrc, prelude::*};
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly},
    objc2_app_kit::{NSApplication, NSBackingStoreType, NSWindow, NSWindowStyleMask},
    objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize},
};

/// A page's pixels: a letter page about 2000 pixels wide.
const PAGE: (u32, u32) = (2000, 2588);
/// The pages on screen at once.
const HELD: usize = 8;

/// The pages asked for so far.
static ASKED: AtomicUsize = AtomicUsize::new(0);
/// The pages whose picture was shown so far.
static SHOWN: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static PIXELS: RefCell<Option<Arc<[u8]>>> = const { RefCell::new(None) };
}

/// A page of pixels that do not compress, every alpha 255.
fn pixels() -> Arc<[u8]> {
    PIXELS.with_borrow_mut(|pixels| {
        pixels
            .get_or_insert_with(|| {
                let mut seed = 1u32;
                (0..PAGE.0 * PAGE.1)
                    .flat_map(|_| {
                        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        let [r, g, b, _] = seed.to_be_bytes();
                        [r, g, b, 255]
                    })
                    .collect()
            })
            .clone()
    })
}

/// The page each slot shows once `asked` pages were asked for: page `n`
/// takes the place of page `n - HELD`.
fn page_in(slot: usize, asked: usize) -> usize {
    asked.saturating_sub(slot + 1) / HELD
}

/// Whether the bench's variable `name` is `value`.
fn asks(name: &str, value: &str) -> bool {
    std::env::var(format!("NSH_RGBA_PAGES_BENCH_{name}")).is_ok_and(|v| v == value)
}

/// The next page's buffer for `slot`, as `NSH_RGBA_PAGES_BENCH_BUFFERS` says.
fn buffer(slot: usize) -> Arc<[u8]> {
    thread_local! {
        static KEPT: RefCell<[Option<Arc<[u8]>>; HELD]> = const { RefCell::new([const { None }; HELD]) };
    }
    let shared = pixels();
    if asks("BUFFERS", "kept") {
        let own: Arc<[u8]> = Arc::from(&shared[..]);
        KEPT.with_borrow_mut(|kept| kept[slot] = Some(own.clone()));
        own
    } else if asks("BUFFERS", "dropped") {
        Arc::from(&shared[..])
    } else {
        shared
    }
}

#[component]
fn Scene() -> impl IntoElement {
    let asked = signal(0usize);
    set_interval(Duration::from_millis(2), move || {
        let next = ASKED.load(Ordering::SeqCst);
        if asked.get_untracked() != next {
            asked.set(next);
        }
    });
    let filter = asks("FILTER", "1");
    view()
        .size_full()
        .flex_row()
        .flex_wrap()
        .children((0..HELD).map(move |slot| {
            let page = signal(0usize);
            effect(move || page.set(page_in(slot, asked.get())));
            image(move || {
                page.get();
                // A new source: nothing is cached.
                ImageSrc::rgba(PAGE.0, PAGE.1, buffer(slot))
            })
            .w(px(200.0))
            .h(px(260.0))
            .when(filter, |image| image.invert(1.0))
            .on_load(
                move |_: &nsh_core::Size<nsh_core::geometry::DevicePixels>| {
                    SHOWN.fetch_add(1, Ordering::SeqCst);
                },
            )
        }))
}

/// The CPU time this thread has used.
fn thread_cpu() -> Duration {
    // SAFETY: an all-zero timespec is valid, and the call writes it.
    let mut time: libc::timespec = unsafe { std::mem::zeroed() };
    // SAFETY: `time` is valid writable storage.
    let ok = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    assert_eq!(ok, 0);
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

/// One short turn of the run loop.
fn turn() {
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.001));
}

/// Runs the loop until `pages` pages were shown and their pictures reached
/// the screen: the main thread's longest turn, in CPU time, and the time the
/// last one took to show.
fn show(pages: usize) -> (Duration, Duration) {
    let start = Instant::now();
    let end = start + Duration::from_secs(10);
    let mut longest = Duration::ZERO;
    let mut settled = None;
    loop {
        let before = thread_cpu();
        turn();
        if settled.is_none() && SHOWN.load(Ordering::SeqCst) >= pages {
            // Commits the picture, if the turn did not.
            objc2_quartz_core::CATransaction::flush();
            settled = Some(Instant::now());
        }
        longest = longest.max(thread_cpu() - before);
        if let Some(shown) = settled
            && shown.elapsed() > Duration::from_millis(60)
        {
            return (longest, shown - start);
        }
        assert!(Instant::now() < end, "page {pages} never showed");
    }
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

pub(super) fn run() {
    let Some(pages) = std::env::var("NSH_RGBA_PAGES_BENCH")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
    else {
        return;
    };
    let mtm = MainThreadMarker::new().expect("the bench runs on the main thread");
    NSApplication::sharedApplication(mtm).finishLaunching();
    // SAFETY: The window is created on the process main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(840.0, 560.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: This scope retains the window until after it closes.
    unsafe { window.setReleasedWhenClosed(false) };
    let app = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (840, 560),
            ..Default::default()
        },
    );
    window.setContentView(Some(&app.view()));
    ASKED.store(0, Ordering::SeqCst);
    app.load(platform::App::Rust(platform::Root::of::<Scene>()));
    crate::test_window::show_invisible(&window);
    // Every slot starts with a page.
    show(HELD);

    let (mut cpu, mut longest, mut shown) = (Vec::new(), Vec::new(), Vec::new());
    for n in 1..=pages {
        let before = thread_cpu();
        ASKED.store(HELD + n, Ordering::SeqCst);
        let (turn, time) = show(HELD + n);
        longest.push(turn.as_secs_f64() * 1000.0);
        shown.push(time.as_secs_f64() * 1000.0);
        cpu.push((thread_cpu() - before).as_secs_f64() * 1000.0);
    }
    println!(
        "rgba pages bench: {pages} pages of {}x{}, main thread per page: cpu median {:.2} ms, longest turn median {:.2} ms, max {:.2} ms; new source to shown median {:.2} ms",
        PAGE.0,
        PAGE.1,
        median(&mut cpu),
        median(&mut longest),
        longest[longest.len() - 1],
        median(&mut shown),
    );
    let footprint = std::process::Command::new("/usr/bin/footprint")
        .args(["-p", &std::process::id().to_string()])
        .output();
    if let Ok(out) = footprint {
        for line in String::from_utf8_lossy(&out.stdout).lines().filter(|l| {
            ["phys_footprint", "IOSurface", "CoreAnimation", "CG "]
                .iter()
                .any(|name| l.contains(name))
        }) {
            println!("  {}", line.trim());
        }
    }
    app.stop();
    window.close();
}
