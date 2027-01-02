//! What a client reads of a list in a scroll view: the list and its items,
//! the place of each among all of them though only those near the viewport
//! have views, and the scroll area's contents, without which VoiceOver stays
//! on the first item of a list that is all a scroll view holds.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use nsh_core::{element::Root, prelude::*};
use nsh_platform_macos::{
    AppOptions, AppView,
    objc2::{MainThreadMarker, MainThreadOnly, msg_send, rc::Retained, runtime::AnyObject},
    objc2_app_kit::{NSApplication, NSBackingStoreType, NSWindow, NSWindowStyleMask},
    objc2_foundation::{NSArray, NSDate, NSNumber, NSPoint, NSRect, NSRunLoop, NSSize, NSString},
};

const ITEMS: usize = 400;

/// The test sets it to scroll to the end of the list.
static TO_END: AtomicBool = AtomicBool::new(false);

#[component]
fn Screen() -> impl IntoElement {
    let area = element_ref();
    set_interval(Duration::from_millis(20), move || {
        if TO_END.swap(false, Ordering::SeqCst) {
            area.scroll_to_end(false);
        }
    });
    scroll()
        .element_ref(&area)
        .size_full()
        .child(
            view()
                .role(AccessibilityRole::List)
                .children((1..=ITEMS).map(|n| {
                    view()
                        .role(AccessibilityRole::ListItem)
                        .h(px(30.))
                        .child(text(format!("Entry {n}")))
                })),
        )
}

/// The attribute `name` of `element`, which AppKit has no getter for.
fn attribute(element: &AnyObject, name: &str) -> Option<Retained<AnyObject>> {
    // SAFETY: views and what they list as children answer AppKit's attributes.
    unsafe { msg_send![element, accessibilityAttributeValue: &*NSString::from_str(name)] }
}

fn number(element: &AnyObject, name: &str) -> Option<usize> {
    let value = attribute(element, name)?.downcast::<NSNumber>().ok()?;
    Some(value.as_usize())
}

fn contents(element: &AnyObject) -> Vec<Retained<AnyObject>> {
    let value = attribute(element, "AXContents").and_then(|v| v.downcast::<NSArray>().ok());
    value.iter().flatten().collect()
}

fn children(element: &AnyObject) -> Vec<Retained<AnyObject>> {
    // SAFETY: a view, or what it lists as its children: both implement
    // NSAccessibility.
    let value: Option<Retained<NSArray>> = unsafe { msg_send![element, accessibilityChildren] };
    value.iter().flatten().collect()
}

fn role(element: &AnyObject) -> String {
    // SAFETY: as in `children`.
    let role: Option<Retained<NSString>> = unsafe { msg_send![element, accessibilityRole] };
    role.map(|s| s.to_string()).unwrap_or_default()
}

fn scroll_area(element: &AnyObject) -> Option<Retained<AnyObject>> {
    children(element).into_iter().find_map(|c| {
        if role(&c) == "AXScrollArea" {
            return Some(c);
        }
        scroll_area(&c)
    })
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    let _application = NSApplication::sharedApplication(mtm);
    // SAFETY: ordinary AppKit window, kept alive until the app stops.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(40., 30.), NSSize::new(300., 300.)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { window.setReleasedWhenClosed(false) };
    let app = AppView::new(
        mtm,
        AppOptions {
            size: (300, 300),
            ..Default::default()
        },
    );
    window.setContentView(Some(&app.view()));
    crate::test_window::show_background(&window);
    app.load(Root::of::<Screen>().into());
    let root = app.view();

    until("the list", || {
        scroll_area(&root).is_some_and(|area| !contents(&area).is_empty())
    });
    let area = scroll_area(&root).unwrap();
    let roles =
        |all: Vec<Retained<AnyObject>>| -> Vec<String> { all.iter().map(|e| role(e)).collect() };
    assert_eq!(roles(children(&area)), ["AXList", "AXScrollBar"]);
    assert_eq!(roles(contents(&area)), ["AXList"]);

    let list = contents(&area).remove(0);
    // SAFETY: the list is a view.
    let subrole: Option<Retained<NSString>> = unsafe { msg_send![&*list, accessibilitySubrole] };
    assert_eq!(subrole.unwrap().to_string(), "AXContentList");
    let places = || -> Vec<(usize, String)> {
        let items = children(&list);
        items
            .iter()
            .map(|item| {
                assert_eq!(role(item), "AXGroup");
                assert_eq!(number(item, "AXARIASetSize"), Some(ITEMS));
                let text = children(item).remove(0);
                // SAFETY: the text is a view.
                let value: Option<Retained<AnyObject>> =
                    unsafe { msg_send![&*text, accessibilityValue] };
                let value = value.unwrap().downcast::<NSString>().unwrap();
                (number(item, "AXARIAPosInSet").unwrap(), value.to_string())
            })
            .collect()
    };
    let first = places();
    assert_eq!(first[0], (1, "Entry 1".into()));
    assert!(first.len() < ITEMS, "every item has a view");

    TO_END.store(true, Ordering::SeqCst);
    until("the end of the list", || {
        places().last().is_some_and(|(place, _)| *place == ITEMS)
    });
    let last = places();
    assert!(last[0].0 > 1, "the first item still has a view");
    for (place, name) in first.iter().chain(&last) {
        assert_eq!(*name, format!("Entry {place}"));
    }

    app.stop();
    window.close();
    println!("accessibility list: ok");
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.02));
    }
}
