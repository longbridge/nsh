//! T-J1009 throwaway: main-thread instructions of changing 200 texts, and what is announced.
use nsh_core::{element::Root, prelude::*};
use nsh_platform_macos::{
    AppOptions, AppView,
    objc2::{MainThreadMarker, MainThreadOnly, msg_send, rc::{Retained, autoreleasepool}, runtime::AnyObject},
    objc2_app_kit::{NSApplication, NSBackingStoreType, NSWindow, NSWindowStyleMask},
    objc2_foundation::{NSArray, NSDate, NSPoint, NSRect, NSRunLoop, NSSize},
};
use std::{sync::atomic::{AtomicUsize, Ordering::SeqCst}, time::Duration};
static UP: AtomicUsize = AtomicUsize::new(0);
static STEP: AtomicUsize = AtomicUsize::new(0);
unsafe extern "C" { fn thread_selfcounts(kind: i32, out: *mut u64, n: usize) -> i32; }
fn main_thread() -> u64 {
    let mut c = [0u64; 2];
    assert_eq!(unsafe { thread_selfcounts(1, c.as_mut_ptr(), 16) }, 0);
    c[0]
}
const N: usize = 200;
fn step() -> Signal<usize> {
    let step = signal(0usize);
    set_interval(Duration::from_millis(5), move || {
        let wanted = STEP.load(SeqCst);
        if step.get_untracked() != wanted { step.set(wanted); }
    });
    step
}
/// Its height changes in the same update as the texts.
fn end(step: Signal<usize>) -> impl IntoElement {
    view().h(move || px(5. + (step.get() % 2) as f32)).on_layout(|_: &nsh_core::Bounds<Points>| { UP.fetch_add(1, SeqCst); })
}
/// `inside`: how many of the texts are in a live region.
fn page(region: bool, inside: usize) -> impl IntoElement {
    let step = step();
    let row = move |i: usize| {
        let live = if i < inside { LiveRegion::Polite } else { LiveRegion::None };
        view().flex_row().h(px(12.)).accessibility_live_region(live)
            .child(view().child(text(move || format!("Row {i} is {}", 10 + step.get() % 7)).font_size(px(9.))))
    };
    view().child(view().child(view().child(view().child(view().children((0..N).map(row))))))
        .child(view().accessibility_live_region(if region { LiveRegion::Polite } else { LiveRegion::None }).child(text("Ready")))
        .child(end(step))
}
#[component] fn NoRegion() -> impl IntoElement { page(false, 0) }
#[component] fn Elsewhere() -> impl IntoElement { page(true, 0) }
#[component] fn OneInside() -> impl IntoElement { page(true, 1) }
#[component] fn AllInside() -> impl IntoElement { page(true, N) }
/// What an app writes: the steps of a save.
#[component]
fn Saves() -> impl IntoElement {
    let step = step();
    let pick = move |t: [&'static str; 6]| move || t[step.get() % 6];
    let polite = || view().accessibility_live_region(LiveRegion::Polite);
    view()
        .child(polite().child(text(pick(["plain Saving", "plain Saved", "plain Saved", "", "plain back", "plain back"]))))
        .child(text(pick(["own 1", "own 2", "own 2", "own 2", "own 2", "own 3"])).accessibility_live_region(LiveRegion::Assertive))
        .child(polite().child(text(pick(["level 1", "level 2", "level 2", "level 2", "level 2", "level 2"])).role(AccessibilityRole::Header).accessibility_level(move || if step.get() < 3 { 1 } else { 2 })))
        .child(polite().child(text(pick(["", "", "from empty", "from empty", "from empty", "from empty"]))))
        .child(polite().child(when(move || step.get() >= 2, || text("shown later"))))
        .child(text(pick(["not live 1", "not live 2", "not live 3", "not live 4", "not live 5", "not live 6"])))
        .child(polite().accessibility_elements_hidden(true).child(text(pick(["hidden 1", "hidden 2", "hidden 3", "hidden 4", "hidden 5", "hidden 6"]))))
        .child(view().role(AccessibilityRole::Alert).child(text(pick(["alert 1", "alert 1", "alert 1", "alert 1", "alert 2", "alert 2"]))))
        .child(polite().child(text(pick(["1", "2", "3", "4", "5", "6"])).label(move || Some(format!("labelled {}", step.get() / 3)))))
        .child(end(step))
}
fn read(e: &AnyObject) {
    let _: Option<Retained<AnyObject>> = unsafe { msg_send![e, accessibilityValue] };
    let c: Option<Retained<NSArray>> = unsafe { msg_send![e, accessibilityChildren] };
    for c in c.iter().flat_map(|c| c.iter()) { read(&c); }
}
fn turn(ms: f64) {
    autoreleasepool(|_| NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(ms / 1e3)));
}
fn main() {
    let scene = std::env::args().nth(1).unwrap_or_default();
    let root: fn() -> Root = match scene.as_str() {
        "none" => Root::of::<NoRegion>, "elsewhere" => Root::of::<Elsewhere>, "one" => Root::of::<OneInside>, "all" => Root::of::<AllInside>,
        "say" => Root::of::<Saves>, _ => return,
    };
    let mtm = MainThreadMarker::new().unwrap();
    let _a = NSApplication::sharedApplication(mtm);
    let window = unsafe { NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(mtm),
        NSRect::new(NSPoint::new(40., 30.), NSSize::new(400., 800.)), NSWindowStyleMask::Titled, NSBackingStoreType::Buffered, false) };
    unsafe { window.setReleasedWhenClosed(false) };
    let app = AppView::new(mtm, AppOptions { size: (400, 800), ..Default::default() });
    window.setContentView(Some(&app.view()));
    app.load(root().into());
    while UP.load(SeqCst) == 0 { turn(5.); }
    for _ in 0..20 { turn(10.); }
    if std::env::var("ASK").is_ok() { read(&app.view()); for _ in 0..10 { turn(5.); } }
    if scene == "say" {
        for s in 1..6 { println!("step {s}"); STEP.store(s, SeqCst); for _ in 0..12 { turn(10.); } }
        std::process::exit(0);
    }
    let rounds: usize = std::env::var("ROUNDS").ok().and_then(|n| n.parse().ok()).unwrap_or(60);
    let mut all = vec![];
    for s in 1..=rounds + 5 {
        let up = UP.load(SeqCst);
        STEP.store(s, SeqCst);
        let mut waited = 0;
        while UP.load(SeqCst) == up { std::thread::sleep(Duration::from_millis(1)); waited += 1; if waited > 400 { turn(1.); } }
        // The engine is done and its update waits for the main thread.
        std::thread::sleep(Duration::from_millis(12));
        let a = main_thread();
        for _ in 0..3 { turn(2.); }
        if s > 5 { all.push(main_thread() - a); }
    }
    all.sort();
    println!("{scene} min {} median {}", all[0], all[all.len() / 2]);
    std::process::exit(0);
}
