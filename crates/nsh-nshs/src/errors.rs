//! What the app throws and does not catch.

use std::cell::RefCell;

use crate::{Shared, extensions};

/// `message` (an error's, with its stack) as the app's author sees it: its
/// own frames, not those of the runtime's modules, which are Rust on QuickJS.
pub(crate) fn shown(message: &str) -> String {
    let runtime = ["(nsh:", "(nsh/", "(nsh-reactive:", "(<prelude:"];
    let of_runtime = |line: &str| {
        let frame = line.trim_start().strip_prefix("at ");
        frame.is_some_and(|frame| runtime.iter().any(|of| frame.contains(of)))
    };
    let lines = message.split_inclusive('\n');
    let own: String = lines.filter(|line| !of_runtime(line)).collect();
    // (The line break before a frame left out at the end.)
    let own = match own.len() < message.len() && !message.ends_with('\n') {
        true => own.trim_end_matches('\n'),
        false => &own,
    };
    extensions::shown(own)
}

/// Tells the engine (or logs) what the app threw and did not catch.
pub(crate) fn uncaught(shared: &RefCell<Shared>, message: &str) {
    let (handler, budget) = {
        let mut s = shared.borrow_mut();
        if s.extensions.threw(message) {
            return;
        }
        (s.on_error.clone(), s.budget.clone())
    };
    if budget.stopping() {
        return;
    }
    let message = &shown(message);
    match handler {
        Some(handler) => handler(message),
        None => log::error!(target: "js", "uncaught exception: {message}"),
    }
}

/// [`uncaught`] for what a call of the app's code ended with.
pub(crate) fn failed(shared: &RefCell<Shared>, interrupted: bool, message: &str) {
    let budget = {
        let mut s = shared.borrow_mut();
        s.stopped |= interrupted;
        s.budget.clone()
    };
    if let Some(message) = budget.classify(interrupted, message) {
        uncaught(shared, &message);
    }
}

/// Whether `error` is what a module of the app that waited (a top-level
/// `await`) ended with.
pub(crate) fn of_module(error: &nshs::Error) -> bool {
    match error {
        nshs::Error::Runtime(e) => e.stack.iter().any(|f| f.starts_with("<module> <step>")),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::shown;

    #[test]
    fn frames_of_the_runtime_are_left_out() {
        let of_app = "TypeError: no\n    at f (App.tsx:3:5)";
        assert_eq!(shown(of_app), of_app);
        let through = "Error: no\n    at f (App.tsx:3:5)\n    at run (nsh:rt:9:1)\n    at <module> (App.tsx:9:1)\n";
        assert_eq!(
            shown(through),
            "Error: no\n    at f (App.tsx:3:5)\n    at <module> (App.tsx:9:1)\n"
        );
        assert_eq!(
            shown("Error: no\n    at make (nsh:components:1:1)"),
            "Error: no"
        );
        assert_eq!(shown("text\n"), "text\n");
    }
}
