//! #6252: an input draws its text and placeholder in the `fontSmoothing` it
//! inherits, as `Text` does: under `antialiased`, without the font smoothing
//! that darkens the stems. Single-line fields (idle and edited), their
//! placeholders (masked ones too), multiline text views and their
//! placeholders each draw lighter than under `auto`, and go back when the
//! smoothing changes back. The multiline text view keeps TextKit 2. Read
//! from a real `AppView` in a window, each input drawn into a bitmap that
//! allows font smoothing, as the screen does.
//!
//! `NSH_INPUT_SMOOTHING_CHECK_ONLY=1` runs this check alone.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use nsh_base::input;
use nsh_core::{FontSmoothing, LineHeight, prelude::*};
use nsh_platform_macos::{
    self as platform,
    objc2::{ClassType, MainThreadMarker, MainThreadOnly, Message, msg_send, rc::Retained},
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSBackingStoreType, NSGraphicsContext,
        NSTextElementProvider, NSTextField, NSTextInputClient, NSTextLayoutFragment, NSTextView,
        NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSRange, NSRect, NSRunLoop, NSSize, NSString},
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextGetBytesPerRow, CGBitmapContextGetData, CGColorSpace,
    CGContext, CGImageAlphaInfo, CGImageByteOrderInfo, kCGColorSpaceSRGB,
};

/// The inputs' smoothing: `antialiased` when set, `auto` otherwise.
static ANTIALIASED: AtomicBool = AtomicBool::new(false);

const TEXT: &str = "Hamburgefonstiv";
const INPUTS: [&str; 5] = ["line", "line-hint", "masked-hint", "area", "area-hint"];

#[component]
fn Page() -> impl IntoElement {
    let antialiased = signal(false);
    set_interval(Duration::from_millis(5), move || {
        let now = ANTIALIASED.load(Ordering::SeqCst);
        if antialiased.get_untracked() != now {
            antialiased.set(now);
        }
    });
    let field = |id: &'static str| {
        input()
            .test_id(id)
            .w(px(240.0))
            .h(px(32.0))
            .text_size(px(15.0))
            .text_color(rgb(0x111111))
            .placeholder_color(rgb(0x111111))
    };
    view()
        .size_full()
        .p(px(24.0))
        .gap(px(8.0))
        .bg(rgb(0xffffff))
        .style_with(move |s| {
            s.font_smoothing(if antialiased.get() {
                FontSmoothing::Antialiased
            } else {
                FontSmoothing::Auto
            })
        })
        .child(field("line").default_value(TEXT))
        .child(field("line-hint").placeholder(TEXT))
        .child(field("masked-hint").masked(true).placeholder(TEXT))
        .child(
            field("area")
                .multiline(true)
                .auto_correct(false)
                .h(px(40.0))
                .default_value(TEXT),
        )
        .child(
            field("area-hint")
                .multiline(true)
                .h(px(40.0))
                .placeholder(TEXT),
        )
        .child(
            field("tight")
                .multiline(true)
                .auto_correct(false)
                .font_family("Georgia")
                .line_height(LineHeight::Points(px(8.0)))
                .text_center()
                .h(px(40.0)),
        )
        .child(
            field("spaced")
                .multiline(true)
                .auto_correct(false)
                .font_family("Menlo")
                .line_height(LineHeight::Points(px(48.0)))
                .text_right()
                .h(px(52.0)),
        )
}

fn find(view: &NSView, matches: &dyn Fn(&NSView) -> bool) -> Option<Retained<NSView>> {
    if matches(view) {
        return Some(view.retain());
    }
    view.subviews()
        .iter()
        .find_map(|child| find(&child, matches))
}

fn input_view(root: &NSView, id: &str) -> Option<Retained<NSView>> {
    find(root, &|v| {
        v.accessibilityIdentifier()
            .is_some_and(|s| s.to_string() == id)
    })
}

fn settle() {
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.05));
}

/// Runs the loop until `done`, failing with `what` after a few seconds.
fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        settle();
    }
}

/// The summed coverage of what `view` and its subviews draw, into a
/// bitmap that allows font smoothing and turns it on, as the screen's
/// contexts do (and NSH's text rasters).
fn ink(view: &NSView) -> u64 {
    let bounds = view.bounds();
    let (w, h) = (
        bounds.size.width.ceil() as usize,
        bounds.size.height.ceil() as usize,
    );
    let pixels = bitmap(w, h, |context| {
        let graphics = NSGraphicsContext::graphicsContextWithCGContext_flipped(context, false);
        view.displayRectIgnoringOpacity_inContext(bounds, &graphics);
    });
    let (rgba, _) = pixels.as_chunks::<4>();
    rgba.iter().map(|pixel| u64::from(pixel[3])).sum()
}

fn bitmap(w: usize, h: usize, draw: impl FnOnce(&CGContext)) -> Vec<u8> {
    // SAFETY: a constant of CoreGraphics; CoreGraphics allocates the pixels
    // (null data) and frees them with the context.
    let context = unsafe {
        let space = CGColorSpace::with_name(Some(kCGColorSpaceSRGB)).unwrap();
        CGBitmapContextCreate(
            std::ptr::null_mut(),
            w,
            h,
            8,
            w * 4,
            Some(&space),
            CGImageAlphaInfo::PremultipliedLast.0 | CGImageByteOrderInfo::Order32Big.0,
        )
    }
    .unwrap();
    CGContext::set_allows_font_smoothing(Some(&context), true);
    CGContext::set_should_smooth_fonts(Some(&context), true);
    draw(&context);
    let stride = CGBitmapContextGetBytesPerRow(Some(&context));
    // SAFETY: the context's `stride * h` bytes, which it keeps.
    let pixels = unsafe {
        std::slice::from_raw_parts(
            CGBitmapContextGetData(Some(&context)).cast::<u8>(),
            stride * h,
        )
    };
    pixels.to_vec()
}

fn text_view(root: &NSView, id: &str) -> Retained<NSTextView> {
    let area = input_view(root, id).unwrap();
    find(&area, &|v| v.downcast_ref::<NSTextView>().is_some())
        .unwrap()
        .downcast::<NSTextView>()
        .unwrap()
}

fn paragraph(view: &NSTextView) -> Retained<NSTextLayoutFragment> {
    let manager = view.textLayoutManager().unwrap();
    let range = manager.textContentManager().unwrap().documentRange();
    manager.ensureLayoutForRange(&range);
    let fragment = manager
        .textLayoutFragmentForLocation(&range.location())
        .unwrap();
    assert_eq!(fragment.class().name().to_str(), Ok("NshInputTextFragment"));
    fragment
}

fn draw_system(fragment: &NSTextLayoutFragment, point: NSPoint, context: &CGContext) {
    // SAFETY: NSTextLayoutFragment's own drawing on its subclass, with the same point and context.
    unsafe {
        msg_send![super(fragment, NSTextLayoutFragment::class()), drawAtPoint: point, inContext: context]
    }
}

fn check_clipped_paragraph(view: &NSTextView, case: &str) {
    let fragment = paragraph(view);
    let frame = fragment.layoutFragmentFrame();
    let width = frame.size.width.ceil() + 8.0;
    let height = frame.size.height.ceil() + 8.0;
    let band = 53.0;
    assert!(height > band * 2.0, "{case} height {height}");
    for top in [0.0, height / 2.0 + 0.5, height - band] {
        let draw = |scale: f64, system: bool| {
            bitmap(
                (width * scale) as usize,
                (band * scale) as usize,
                |context| {
                    CGContext::translate_ctm(Some(context), 0.0, band * scale);
                    CGContext::scale_ctm(Some(context), scale, -scale);
                    let point = NSPoint::new(4.0, 4.0 - top);
                    if system {
                        CGContext::set_should_smooth_fonts(
                            Some(context),
                            !ANTIALIASED.load(Ordering::SeqCst),
                        );
                        draw_system(&fragment, point, context);
                    } else {
                        fragment.drawAtPoint_inContext(point, context);
                    }
                },
            )
        };
        for scale in [1.0, 2.0] {
            let expected = draw(scale, true);
            assert!(
                expected.iter().any(|&byte| byte != 0),
                "{case} blank at {top}"
            );
            assert!(
                draw(scale, false) == expected,
                "{case} differs at {top} ({scale}x)"
            );
        }
    }
}

fn bench_drawing(view: &NSTextView) {
    assert!(!view.isContinuousSpellCheckingEnabled());
    assert!(!view.isAutomaticSpellingCorrectionEnabled());
    let unit = "工作区检查、项目说明和工具输出文字。";
    for repeats in [1, 900] {
        let text = NSString::from_str(&unit.repeat(repeats));
        view.setString(&text);
        view.setSelectedRange(NSRange::new(text.length(), 0));
        let fragment = paragraph(view);
        let frame = fragment.layoutFragmentFrame();
        let bottom = (frame.size.height - 222.0).max(0.0);
        let point = NSPoint::new(frame.origin.x, -bottom);
        let draws = [draw_system, NSTextLayoutFragment::drawAtPoint_inContext];
        let (warmup, count) = if repeats == 1 { (200, 1001) } else { (4, 31) };
        let mut samples = [Vec::with_capacity(count), Vec::with_capacity(count)];
        bitmap(480, 444, |context| {
            CGContext::translate_ctm(Some(context), 0.0, 444.0);
            CGContext::scale_ctm(Some(context), 2.0, -2.0);
            let clip = CGContext::clip_bounding_box(Some(context));
            for i in 0..warmup + count {
                for j in [i % 2, 1 - i % 2] {
                    CGContext::clear_rect(Some(context), clip);
                    let start = Instant::now();
                    draws[j](&fragment, point, context);
                    CGContext::flush(Some(context));
                    if i >= warmup {
                        samples[j].push(start.elapsed());
                    }
                }
            }
        });
        for (name, mut times) in ["TextKit", "NSH"].into_iter().zip(samples) {
            times.sort_unstable();
            println!(
                "input drawing: {} chars, {name}, {count} draws, median {:?}, p95 {:?}",
                text.length(),
                times[count / 2],
                times[count * 95 / 100]
            );
        }
    }
}

fn inks(root: &NSView) -> Vec<u64> {
    INPUTS
        .iter()
        .map(|id| ink(&input_view(root, id).unwrap()))
        .collect()
}

/// Waits for the inputs to draw in `antialiased` smoothing.
fn smoothing(antialiased: bool) {
    ANTIALIASED.store(antialiased, Ordering::SeqCst);
    for _ in 0..6 {
        settle();
    }
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    let app = NSApplication::sharedApplication(mtm);
    app.finishLaunching();
    // SAFETY: window creation and ownership on the main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(200.0, 200.0), NSSize::new(320.0, 400.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: retained here through close.
    unsafe { window.setReleasedWhenClosed(false) };
    let surface = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (320, 400),
            ..Default::default()
        },
    );
    let root = surface.view();
    window.setContentView(Some(&root));
    ANTIALIASED.store(false, Ordering::SeqCst);
    surface.load(platform::App::Rust(platform::Root::of::<Page>()));
    window.makeKeyAndOrderFront(None);
    app.activate();
    until("inputs did not mount", || {
        INPUTS.iter().all(|id| input_view(&root, id).is_some())
    });
    for _ in 0..6 {
        settle();
    }

    // The multiline input's text view stays on TextKit 2.
    let area = text_view(&root, "area");
    assert!(
        area.textLayoutManager().is_some(),
        "the multiline input fell back to TextKit 1"
    );

    let auto = inks(&root);
    smoothing(true);
    let antialiased = inks(&root);
    println!("input_smoothing: {INPUTS:?} auto {auto:?}, antialiased {antialiased:?}");
    for ((id, auto), antialiased) in INPUTS.iter().zip(&auto).zip(&antialiased) {
        assert!(*auto > 0, "{id} drew nothing");
        assert!(
            (*antialiased as f64) < *auto as f64 * 0.97,
            "{id} under antialiased ({antialiased}) is not lighter than under auto ({auto})"
        );
    }

    // The field being edited: its field editor draws the text.
    let line = input_view(&root, "line").unwrap();
    let field = find(&line, &|v| v.downcast_ref::<NSTextField>().is_some())
        .unwrap()
        .downcast::<NSTextField>()
        .unwrap();
    assert!(window.makeFirstResponder(Some(&field)));
    until("the field is not edited", || {
        field.currentEditor().is_some()
    });
    let editor = field
        .currentEditor()
        .unwrap()
        .downcast::<NSTextView>()
        .unwrap();
    // No selection highlight under the glyphs: the caret at the end.
    editor.setSelectedRange(NSRange::new(editor.string().length(), 0));
    settle();
    let edited_antialiased = ink(&editor);
    smoothing(false);
    let edited_auto = ink(&editor);
    println!("input_smoothing: edited auto {edited_auto}, antialiased {edited_antialiased}");
    assert!(edited_auto > 0, "the field editor drew nothing");
    assert!(
        (edited_antialiased as f64) < edited_auto as f64 * 0.97,
        "the edited field under antialiased ({edited_antialiased}) is not lighter than under auto ({edited_auto})"
    );

    // Back to `auto`: as at first.
    assert!(window.makeFirstResponder(None));
    for _ in 0..4 {
        settle();
    }
    assert_eq!(inks(&root), auto, "the inputs did not go back to auto");

    if std::env::var_os("NSH_INPUT_DRAW_BENCH").is_some() {
        bench_drawing(&area);
    }

    let mixed = NSString::from_str(&"שלום العربية Ág fi 中文 👩🏽‍💻 e\u{301} ".repeat(80));
    for id in ["area", "tight", "spaced", "area-hint"] {
        let view = text_view(&root, id);
        view.setString(&mixed);
        view.setSelectedRange(NSRange::new(0, 0));
        assert_eq!(view.isContinuousSpellCheckingEnabled(), id == "area-hint");
        assert_eq!(
            view.isAutomaticSpellingCorrectionEnabled(),
            id == "area-hint"
        );
        check_clipped_paragraph(&view, id);
    }
    let tight = text_view(&root, "tight");
    let marks = format!("A{} 👩🏽‍💻 中文 ", "\u{301}".repeat(10)).repeat(240);
    tight.setString(&NSString::from_str(&marks));
    tight.setSelectedRange(NSRange::new(0, 0));
    check_clipped_paragraph(&tight, "stacked accents");
    smoothing(true);
    check_clipped_paragraph(&area, "antialiased");
    smoothing(false);
    assert!(window.makeFirstResponder(Some(&area)));
    area.setSelectedRange(NSRange::new(0, 4));
    assert_eq!(area.selectedRange(), NSRange::new(0, 4));
    check_clipped_paragraph(&area, "selection");
    area.setSelectedRange(NSRange::new(0, 0));
    super::ime::mark(&window, &NSString::from_str("nihao"));
    assert!(area.hasMarkedText());
    check_clipped_paragraph(&area, "composing");
    area.unmarkText();
    assert!(!area.hasMarkedText());
    check_clipped_paragraph(&area, "after composition");

    surface.stop();
    window.close();
}
