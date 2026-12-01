//! Prototype (#2066, `NSH_PROTO_FLAT`): table cells kept out of the AppKit
//! view hierarchy are still the cells AppKit's accessibility clients read:
//! in their row, holding their text, at their place on screen.

use nsh_core::{element::Root, prelude::*};
use nsh_platform_macos::{
    AppOptions, AppView,
    objc2::{MainThreadMarker, MainThreadOnly, Message, msg_send, rc::Retained, runtime::AnyObject},
    objc2_app_kit::{NSAccessibility, NSApplication, NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask},
    objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize},
};

#[component]
fn Screen() -> impl IntoElement {
    let cell = |name: &'static str| {
        view()
            .role(AccessibilityRole::Cell)
            .w(px(100.))
            .h(px(24.))
            .overflow_hidden()
            .child(text(name))
    };
    view().child(
        view().test_id("table").role(AccessibilityRole::Table).child(
            view()
                .test_id("row")
                .role(AccessibilityRole::Row)
                .flex_row()
                .child(cell("Apple"))
                .child(cell("Pear")),
        ),
    )
}

fn until(mut done: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !done() {
        assert!(std::time::Instant::now() < deadline, "mount timed out");
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.02));
    }
}

fn find(view: &NSView, id: &str) -> Option<Retained<NSView>> {
    if view.accessibilityIdentifier().is_some_and(|i| i.to_string() == id) {
        return Some(view.retain());
    }
    view.accessibilityChildren()?
        .iter()
        .filter_map(|c| c.downcast::<NSView>().ok())
        .find_map(|v| find(&v, id))
}

fn same(a: &AnyObject, b: &AnyObject) -> bool {
    std::ptr::eq(a, b)
}

pub(super) fn run() {
    if std::env::var_os("NSH_PROTO_FLAT").is_none() {
        return;
    }
    let mtm = MainThreadMarker::new().unwrap();
    let _application = NSApplication::sharedApplication(mtm);
    // SAFETY: ordinary AppKit window, kept alive until the app stops.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(0., 0.), NSSize::new(400., 300.)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { window.setReleasedWhenClosed(false) };
    let app = AppView::new(mtm, AppOptions { size: (400, 300), ..Default::default() });
    window.setContentView(Some(&app.view()));
    window.orderFrontRegardless();
    app.load(Root::of::<Screen>().into());
    let root = app.view();
    until(|| {
        find(&root, "row").is_some_and(|r| r.accessibilityChildren().is_some_and(|c| c.count() == 2))
    });
    // Let layout place them.
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.2));
    let row = find(&root, "row").unwrap();
    let cells: Vec<Retained<NSView>> = row
        .accessibilityChildren()
        .unwrap()
        .iter()
        .map(|c| c.downcast::<NSView>().unwrap())
        .collect();
    assert_eq!(cells.len(), 2);
    let mut frames = Vec::new();
    for (cell, name) in cells.iter().zip(["Apple", "Pear"]) {
        assert_eq!(cell.accessibilityRole().unwrap().to_string(), "AXCell");
        // Flat: in no view hierarchy.
        // SAFETY: reading its superview.
        assert!(unsafe { cell.superview() }.is_none(), "{name} cell is a view in a hierarchy");
        assert!(same(&cell.accessibilityParent().unwrap(), row.as_ref()), "{name} parent");
        let kids = cell.accessibilityChildren().unwrap();
        assert_eq!(kids.count(), 1, "{name} children");
        let text = kids.objectAtIndex(0).downcast::<NSView>().unwrap();
        assert!(same(&text.accessibilityParent().unwrap(), cell.as_ref()), "{name} text parent");
        let said = text
            .accessibilityValue()
            .and_then(|v| v.downcast::<objc2_foundation::NSString>().ok())
            .map(|s| s.to_string())
            .or_else(|| text.accessibilityLabel().map(|s| s.to_string()))
            .unwrap_or_default();
        assert_eq!(said, name);
        let f = cell.accessibilityFrame();
        assert_eq!((f.size.width, f.size.height), (100., 24.), "{name} frame {f:?}");
        let t = text.accessibilityFrame();
        assert!(
            t.origin.x >= f.origin.x - 0.5 && t.origin.x + t.size.width <= f.origin.x + f.size.width + 0.5,
            "{name} text {t:?} out of its cell {f:?}"
        );
        frames.push(f);
    }
    assert_eq!(frames[1].origin.x - frames[0].origin.x, 100.);
    assert_eq!(frames[1].origin.y, frames[0].origin.y);
    // Table relationships reach them.
    let table = find(&root, "table").unwrap();
    assert_eq!(table.accessibilityRowCount(), 1);
    assert_eq!(table.accessibilityColumnCount(), 2);
    assert_eq!(table.accessibilityVisibleCells().unwrap().count(), 2);
    let first = table.accessibilityCellForColumn_row(1, 0).unwrap();
    assert!(same(&first, cells[1].as_ref()));
    // A hit inside the second cell reaches it (through its text).
    let p = NSPoint::new(frames[1].origin.x + 10., frames[1].origin.y + 12.);
    // SAFETY: NSAccessibility's hit test on a view.
    let mut hit: Option<Retained<AnyObject>> = unsafe { msg_send![&*root, accessibilityHitTest: p] };
    let mut reached = false;
    while let Some(h) = hit {
        if same(&h, cells[1].as_ref()) {
            reached = true;
            break;
        }
        hit = h.downcast_ref::<NSView>().and_then(|v| v.accessibilityParent());
    }
    assert!(reached, "hit test does not reach the cell");
    window.close();
    println!("flat cells: ok");
}
