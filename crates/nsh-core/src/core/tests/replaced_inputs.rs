//! An input released with the focus, and the one made with `autoFocus` in the
//! same commit: an edit of the old one that comes late is made in the new one.

use super::*;
use crate::tailwind::state::FOCUSED;

fn make(c: &mut Core<FakeEngine>, id: NodeId, parent: NodeId, props: Vec<Prop>) {
    let tag = Tag::Input;
    c.apply(Op::Create { id, tag }).unwrap();
    for prop in props {
        c.apply(Op::SetProp { id, prop }).unwrap();
    }
    let before = None;
    let child = id;
    c.apply(Op::Insert {
        parent,
        child,
        before,
    })
    .unwrap();
}

fn value(text: &str) -> Prop {
    Prop::Value(text.into())
}

/// Input 2 holds `text` and the focus.
fn focused(text: &str) -> Core<FakeEngine> {
    let mut c = core();
    make(&mut c, 2, ROOT_ID, vec![value(text)]);
    c.commit().unwrap();
    c.set_states(2, FOCUSED);
    c.commit();
    c
}

/// The app puts input 3 with `props` in the place of input 2.
fn replaced(text: &str, props: Vec<Prop>) -> Core<FakeEngine> {
    let mut c = focused(text);
    c.apply(Op::Release { id: 2 }).unwrap();
    make(&mut c, 3, ROOT_ID, props);
    c.commit().unwrap();
    c
}

/// The count of edit `edits` in an input whose platform view took its
/// `values`th value last.
fn count(values: u32, edits: u32) -> u32 {
    values << 24 | edits
}

/// An edit of an input, as the engine hands it on: the input the app hears it
/// of, the text and the count; `None` when it is what was reported.
fn heard(
    c: &mut Core<FakeEngine>,
    id: NodeId,
    text: &str,
    count: u32,
) -> Option<(NodeId, String, u32)> {
    c.input_changed(id, text, count);
    let reported = text.to_owned();
    let mut payload = EventPayload::Text {
        text: reported,
        count,
    };
    let to = c.event_target(id, EventKind::ChangeText, &mut payload);
    let EventPayload::Text { text: heard, count } = payload else {
        unreachable!()
    };
    ((to, heard.as_str()) != (id, text)).then_some((to, heard, count))
}

fn late(c: &mut Core<FakeEngine>, text: &str) -> Option<String> {
    let (id, text, edits) = heard(c, 2, text, count(1, 1))?;
    assert_eq!((id, edits), (3, 0));
    Some(text)
}

/// What input 3 is told to show.
fn told(c: &mut Core<FakeEngine>) -> Option<String> {
    c.commit()?.items.iter().find_map(|i| match i {
        MountItem::InputValue { id: 3, text, .. } => Some(text.clone()),
        _ => None,
    })
}

#[test]
fn a_late_edit_goes_to_the_input_in_its_place() {
    let auto = || vec![value("1"), Prop::AutoFocus(true)];
    let mut c = replaced("1", auto());
    assert_eq!(late(&mut c, "12").as_deref(), Some("12"));
    assert_eq!(late(&mut c, "123").as_deref(), Some("123"));
    assert_eq!(told(&mut c).as_deref(), Some("123"));
    // The same text says nothing new.
    assert_eq!(late(&mut c, "123"), None);
    // A key typed in the new one before it shows that goes after it.
    assert_eq!(
        heard(&mut c, 3, "14", count(1, 1)),
        Some((3, "1234".into(), count(1, 1)))
    );

    // Once the focus is elsewhere, nothing is typed in the old one.
    for to in [3, 7] {
        let mut c = replaced("1", auto());
        make(&mut c, 7, ROOT_ID, Vec::new());
        c.commit();
        c.set_states(to, FOCUSED);
        assert_eq!(late(&mut c, "12"), None);
    }
}

#[test]
fn a_late_edit_is_made_on_the_new_inputs_own_text() {
    let auto = |text: &str| vec![value(text), Prop::AutoFocus(true)];
    let mut c = replaced("name", auto(""));
    assert_eq!(late(&mut c, "name2").as_deref(), Some("2"));
    let mut c = replaced("name", auto("city "));
    assert_eq!(late(&mut c, "name2").as_deref(), Some("city 2"));
    // Nothing of another field's text comes with an edit over all of it.
    let mut c = replaced("name", auto(""));
    assert_eq!(late(&mut c, "n"), None);

    // Nor does what is taken out of it take anything out of the new one.
    for (old, new, text) in [
        ("1", "hello", ""),
        ("ab", "abcd", "a"),
        ("name", "hi", "nam"),
    ] {
        let mut c = replaced(old, auto(new));
        assert_eq!(late(&mut c, text), None, "{old} {new}");
        // A key after it is typed.
        let text = format!("{text}x");
        assert_eq!(late(&mut c, &text), Some(format!("{new}x")));
    }
    // What was typed ahead is taken out again, no more.
    let mut c = replaced("name", auto("city "));
    assert_eq!(late(&mut c, "name2").as_deref(), Some("city 2"));
    assert_eq!(late(&mut c, "name").as_deref(), Some("city "));
    assert_eq!(late(&mut c, "nam"), None);

    let short = vec![value("12"), Prop::AutoFocus(true), Prop::MaxLength(Some(3))];
    let mut c = replaced("12", short);
    assert_eq!(late(&mut c, "1234").as_deref(), Some("123"));
}

#[test]
fn what_an_input_method_composed_stays_out_of_another_field() {
    let composed = |text: &str| {
        let mut c = focused("name");
        c.input_composing(2, Some("nameni"));
        c.apply(Op::Release { id: 2 }).unwrap();
        make(&mut c, 3, ROOT_ID, vec![value(text), Prop::AutoFocus(true)]);
        c.commit().unwrap();
        late(&mut c, "name\u{4f60}")
    };
    assert_eq!(composed("name").as_deref(), Some("name\u{4f60}"));
    assert_eq!(composed(""), None);
}

#[test]
fn a_late_edit_is_dropped_without_an_input_that_takes_the_focus() {
    let mut c = replaced("1", vec![value("1")]);
    assert_eq!(late(&mut c, "12"), None);

    // The old one did not have the focus.
    let mut c = core();
    make(&mut c, 2, ROOT_ID, vec![value("1")]);
    c.commit().unwrap();
    c.apply(Op::Release { id: 2 }).unwrap();
    make(&mut c, 3, ROOT_ID, vec![value("1"), Prop::AutoFocus(true)]);
    c.commit().unwrap();
    assert_eq!(late(&mut c, "12"), None);

    // An id that came round is the new view's.
    let mut c = replaced("1", vec![value("1"), Prop::AutoFocus(true)]);
    make(&mut c, 2, ROOT_ID, Vec::new());
    assert_eq!(late(&mut c, "12"), None);
}

#[test]
fn a_late_edit_is_of_the_text_the_old_input_shows() {
    // Sent and emptied, with a key typed before the empty text arrives, then
    // replaced: what was sent does not come back.
    let mut c = focused("hello");
    c.input_changed(2, "hello", count(1, 1));
    c.apply(Op::SetProp {
        id: 2,
        prop: value(""),
    })
    .unwrap();
    c.commit().unwrap();
    assert_eq!(
        heard(&mut c, 2, "hellox", count(1, 2)),
        Some((2, "x".into(), count(1, 2)))
    );
    c.apply(Op::Release { id: 2 }).unwrap();
    make(&mut c, 3, ROOT_ID, vec![value("x"), Prop::AutoFocus(true)]);
    c.commit().unwrap();
    let edit = heard(&mut c, 2, "helloxy", count(1, 3));
    assert_eq!(edit.map(|(_, text, _)| text).as_deref(), Some("xy"));
}

#[test]
fn a_late_edit_of_a_text_not_known_is_dropped() {
    // Too long to keep, and cleared as it is replaced.
    let long = "a".repeat(20_000);
    let mut c = focused(&long);
    c.apply(Op::SetProp {
        id: 2,
        prop: value(""),
    })
    .unwrap();
    c.apply(Op::Release { id: 2 }).unwrap();
    make(&mut c, 3, ROOT_ID, vec![value(""), Prop::AutoFocus(true)]);
    c.commit().unwrap();
    assert_eq!(late(&mut c, &format!("{long}x")), None);
}

#[test]
fn a_late_edit_goes_where_the_focus_ends() {
    // The last of two takes it, and the app's own `focus()` before both.
    for (focus, to) in [(None, 4), (Some(3), 3)] {
        let mut c = focused("1");
        c.apply(Op::Release { id: 2 }).unwrap();
        for id in [3, 4] {
            make(&mut c, id, ROOT_ID, vec![value(""), Prop::AutoFocus(true)]);
        }
        if let Some(id) = focus {
            let command = Command::Focus;
            c.apply(Op::Command { id, command }).unwrap();
        }
        c.commit().unwrap();
        let edit = heard(&mut c, 2, "12", count(1, 1));
        assert_eq!(edit, Some((to, "2".into(), 0)), "{focus:?}");
    }
}

#[test]
fn a_late_edit_of_a_password_goes_to_no_plain_field() {
    for (secure, moved) in [(true, Some("2")), (false, None)] {
        let mut c = core();
        make(&mut c, 2, ROOT_ID, vec![value("1"), Prop::Secure(true)]);
        c.commit().unwrap();
        c.set_states(2, FOCUSED);
        c.commit();
        c.apply(Op::Release { id: 2 }).unwrap();
        let props = vec![value(""), Prop::Secure(secure), Prop::AutoFocus(true)];
        make(&mut c, 3, ROOT_ID, props);
        c.commit().unwrap();
        assert_eq!(late(&mut c, "12").as_deref(), moved);
    }
}

#[test]
fn a_late_edit_stays_in_its_window() {
    // As JS removes a view: out of its parent first, released at the end.
    let stays = |there: bool, reported_before: bool| {
        let mut c = core();
        let (id, tag) = (4, Tag::Modal);
        c.apply(Op::Create { id, tag }).unwrap();
        c.apply(Op::Insert {
            parent: ROOT_ID,
            child: 4,
            before: None,
        })
        .unwrap();
        c.window_ids.insert("other".into(), (4, true));
        make(&mut c, 2, 4, vec![value("1")]);
        c.commit().unwrap();
        c.set_states(2, FOCUSED);
        // Else the focus and the replacement come in one turn.
        if reported_before {
            c.commit();
        }
        c.apply(Op::Remove {
            parent: 4,
            child: 2,
        })
        .unwrap();
        let parent = if there { 4 } else { ROOT_ID };
        make(&mut c, 3, parent, vec![value("1"), Prop::AutoFocus(true)]);
        c.apply(Op::Release { id: 2 }).unwrap();
        c.commit().unwrap();
        late(&mut c, "12")
    };
    for reported_before in [true, false] {
        assert_eq!(stays(true, reported_before).as_deref(), Some("12"));
        assert_eq!(stays(false, reported_before), None);
    }
}

#[test]
fn a_late_edit_stays_in_its_window_when_a_view_around_goes() {
    let insert = |c: &mut Core<FakeEngine>, parent, child| {
        let before = None;
        c.apply(Op::Insert {
            parent,
            child,
            before,
        })
        .unwrap();
    };
    // Window 4 with view 5, and input 2 in it: `taken` goes, out of its
    // parent first, and the new input comes in `to`.
    let stays = |taken: (NodeId, NodeId), to: NodeId, reported_before: bool| {
        let mut c = core();
        for (id, tag) in [(4, Tag::Modal), (5, Tag::View)] {
            c.apply(Op::Create { id, tag }).unwrap();
        }
        insert(&mut c, ROOT_ID, 4);
        insert(&mut c, 4, 5);
        c.window_ids.insert("other".into(), (4, true));
        make(&mut c, 2, 5, vec![value("1")]);
        c.commit().unwrap();
        c.set_states(2, FOCUSED);
        // Else the focus and the replacement come in one turn.
        if reported_before {
            c.commit();
        }
        let (parent, child) = taken;
        c.apply(Op::Remove { parent, child }).unwrap();
        make(&mut c, 3, to, vec![value("1"), Prop::AutoFocus(true)]);
        for id in [child, 2] {
            c.apply(Op::Release { id }).unwrap();
        }
        c.commit().unwrap();
        late(&mut c, "12")
    };
    for reported_before in [true, false] {
        // The view around it, and the window itself.
        let wrapper = (4, 5);
        assert_eq!(stays(wrapper, 4, reported_before).as_deref(), Some("12"));
        assert_eq!(stays(wrapper, ROOT_ID, reported_before), None);
        assert_eq!(stays((ROOT_ID, 4), ROOT_ID, reported_before), None);
    }
}
