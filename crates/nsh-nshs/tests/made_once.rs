//! Components are made once, whatever what they show does.

mod common;

use common::Ui;

#[test]
fn components_shown_by_functions_are_made_once() {
    let mut ui = Ui::start("made_once.tsx");
    let shows = |ui: &Ui, parts: &[&str]| assert_eq!(&ui.texts()[..parts.len()], parts);
    shows(
        &ui,
        &[
            "alone even",
            "one even",
            "two even",
            "a even",
            "b even",
            "next",
        ],
    );
    ui.press("next");
    shows(
        &ui,
        &["alone odd", "one odd", "two odd", "a odd", "b odd", "next"],
    );
    ui.press("next");
    shows(
        &ui,
        &[
            "alone even",
            "one even",
            "two even",
            "more",
            "a even",
            "b even",
        ],
    );
    ui.press("add");
    shows(
        &ui,
        &[
            "alone even",
            "one even",
            "two even",
            "more",
            "c even",
            "a even",
            "b even",
        ],
    );
    ui.press("show");
    assert_eq!(ui.texts().last().unwrap(), "alone one two a b c");
}
