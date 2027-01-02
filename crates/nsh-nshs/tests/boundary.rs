//! What an app throws: error boundaries (`<ErrorBoundary>`), what no
//! boundary catches, and a graph that goes on after it.

mod common;

use common::Ui;

#[test]
fn boundaries_catch_and_reset() {
    let mut ui = Ui::start("boundary.tsx");
    assert_eq!(
        ui.texts(),
        ["count 0", "n0", "n0", "n0", "next", "fail body"]
    );
    // A binding fails: the fallbacks show, the rest of the app follows.
    ui.press("next");
    assert_eq!(
        ui.texts(),
        [
            "count 1",
            "caught binding",
            "outer fallback of binding",
            "an element",
            "next",
            "fail body"
        ]
    );
    // `reset` renders the children again.
    ui.press("caught binding");
    assert_eq!(ui.texts()[..2], ["count 0", "n0"]);
    // A listener.
    ui.press("n0");
    assert_eq!(ui.texts()[..2], ["count 0", "caught press"]);
    ui.press("caught press");
    // An effect.
    ui.press("next");
    ui.press("caught binding");
    ui.press("fail body");
    assert_eq!(ui.texts()[..2], ["count 2", "caught effect"]);
    // The body, when rendered again.
    ui.press("caught effect");
    assert_eq!(ui.texts()[..2], ["count 0", "caught body"]);
    assert!(ui.errors.borrow().is_empty(), "{:?}", ui.errors.borrow());
}

/// A handler that removes its own view, then throws: the boundary around it
/// still catches it, unless it went too.
#[test]
fn a_boundary_catches_what_a_handler_throws_after_it_removed_its_view() {
    let mut ui = Ui::start("removed_throws.tsx");
    assert_eq!(ui.texts(), ["close", "leave", "open"]);
    ui.press("close");
    assert_eq!(ui.texts(), ["caught", "leave", "open"]);
    assert!(ui.errors.borrow().is_empty(), "{:?}", ui.errors.borrow());
    ui.press("leave");
    assert_eq!(ui.texts(), ["caught", "left"]);
    let errors = ui.errors.borrow();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].starts_with("Error: left"), "{errors:?}");
}

/// A component gives its inner view to its caller's `ref` later, from an
/// event: what the view throws still goes to the boundary it is in.
#[test]
fn a_boundary_catches_what_a_view_throws_after_its_ref_was_passed_on() {
    let mut ui = Ui::start("passed_ref.tsx");
    assert_eq!(ui.texts(), ["throw", "pass"]);
    ui.press("pass");
    ui.press("throw");
    assert_eq!(ui.texts(), ["caught", "pass"]);
    assert!(ui.errors.borrow().is_empty(), "{:?}", ui.errors.borrow());
}

/// A view a `ref` was given before it has handlers: what the first one throws
/// goes to the boundary the view is in.
#[test]
fn a_boundary_catches_what_a_handler_throws_that_came_after_the_ref() {
    let mut ui = Ui::start("ref_first.tsx");
    ui.press("throw");
    assert_eq!(ui.texts(), ["caught handler"]);
    assert!(ui.errors.borrow().is_empty(), "{:?}", ui.errors.borrow());
}

/// Without a boundary the first failure is reported once; the other
/// computations and later writes still run.
#[test]
fn uncaught_failures_are_reported_and_the_app_goes_on() {
    let mut ui = Ui::start("uncaught.tsx");
    ui.press("next");
    assert_eq!(ui.texts(), ["n0", "after 1", "next", "reject"]);
    {
        let errors = ui.errors.borrow();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].starts_with("RangeError: bad"), "{errors:?}");
    }
    ui.press("next");
    assert_eq!(ui.texts(), ["n2", "after 2", "next", "reject"]);
    // An unhandled rejection is logged only; a microtask that throws is
    // reported, and the ones after it run.
    ui.press("reject");
    let errors = ui.errors.borrow();
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors[1].starts_with("Error: microtask"), "{errors:?}");
    drop(errors);
    assert_eq!(ui.texts()[1], "after 7");
}
