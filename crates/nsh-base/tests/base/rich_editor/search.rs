//! Find and replace over a session: the matches the views highlight,
//! `findNext` / `findPrevious` selecting them, and replacements as one
//! undoable change.

use nsh_base::rich_editor::{commands::CommandRegistry, search::SearchQuery};

use super::*;

fn run(session: &EditorSession, name: &str, args: Value) {
    let schema = session.state().schema().clone();
    let command = CommandRegistry::builtin()
        .make(name, &args, &schema)
        .unwrap();
    assert!(session.run(&command));
}

fn text(session: &EditorSession) -> String {
    doc_text(session.state().doc())
}

fn selected(session: &EditorSession) -> (usize, usize) {
    let state = session.state();
    let selection = state.selection();
    (selection.from(), selection.to())
}

#[test]
fn find_next_and_previous_select_each_match_and_wrap() {
    let s = session(paragraphs(&["one two one", "two"]));
    let result = s.set_search(SearchQuery::new("two"));
    assert_eq!(result.count, 2);
    assert_eq!(result.current, Some(0));

    assert!(s.find_next());
    assert_eq!(selected(&s), (5, 8));
    assert_eq!(s.search_result().current, Some(0));

    assert!(s.find_next());
    assert_eq!(selected(&s), (14, 17));

    // Past the last match, the first is next.
    assert!(s.find_next());
    assert_eq!(selected(&s), (5, 8));

    // Before the first, the last is previous.
    assert!(s.find_previous());
    assert_eq!(selected(&s), (14, 17));

    s.clear_search();
    let result = s.search_result();
    assert_eq!(result.count, 0);
    assert_eq!(result.current, None);
}

#[test]
fn replace_changes_the_current_match_and_selects_the_next() {
    let s = session(paragraphs(&["cat cat"]));
    s.set_search(SearchQuery::new("cat"));
    assert!(s.find_next());
    assert!(s.replace("dog"));
    assert_eq!(text(&s), "dog cat");
    assert_eq!(selected(&s), (5, 8));
}

#[test]
fn replace_all_is_one_undo_step() {
    let s = session(paragraphs(&["one two one"]));
    s.set_search(SearchQuery::new("one"));
    assert_eq!(s.replace_all("1"), 2);
    assert_eq!(text(&s), "1 two 1");

    run(&s, "undo", json!(null));
    assert_eq!(text(&s), "one two one");
}

#[test]
fn an_invalid_regular_expression_is_reported() {
    let s = session(paragraphs(&["a"]));
    let result = s.set_search(SearchQuery::new("(").regex(true));
    assert_eq!(result.count, 0);
    assert!(result.error.is_some());
}
