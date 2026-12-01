//! The host attributes a view gives a nested component's element go on the
//! node of that component's root, over the root's own: its tooltip, focus
//! stop and the screen readers' description, value, actions, active
//! descendant and controlled element.

use std::{cell::RefCell, time::Duration};

use super::*;
use crate::{
    AccessibilityActionDef, AccessibilityValue, PayloadValue,
    element::{Props, Root, Scope},
    prelude::*,
};

thread_local! {
    static HEARD: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static STEP: Cell<Option<Signal<u8>>> = const { Cell::new(None) };
}

fn action(name: &str, label: Option<&str>) -> AccessibilityActionDef {
    AccessibilityActionDef {
        name: name.into(),
        label: label.map(Into::into),
    }
}

fn heard() -> Vec<String> {
    HEARD.with(|h| std::mem::take(&mut *h.borrow_mut()))
}

#[derive(Clone, PartialEq, Props)]
struct ActsProps {
    /// What its root says of itself.
    #[prop(default = "own".into())]
    says: crate::element::Prop<SharedString>,
}

/// A pressable root that describes itself, offers `activate` and hears the
/// actions performed on it.
#[component]
fn Acts(props: ActsProps, _cx: Scope<NoEvent>) -> impl IntoElement {
    view()
        .size_10()
        .label("acts")
        .accessibility_description(props.says)
        .accessibility_actions(vec![action("activate", None)])
        .on_press(|| {})
        .on_accessibility_action(|name: &str| {
            HEARD.with(|h| h.borrow_mut().push(format!("own {name}")))
        })
}

/// [`Acts`] given every host attribute while the step is 0, none after; a
/// row and a list it names.
#[component]
fn Gives() -> impl IntoElement {
    let step = signal(0u8);
    STEP.with(|s| s.set(Some(step)));
    let row = element_ref();
    let list = element_ref();
    view()
        .child(dynamic(move || {
            let acts = acts();
            match step.get() {
                0 => acts
                    .accessibility_description("given")
                    .accessibility_value(Some(AccessibilityValue {
                        text: Some("3 of 5".into()),
                        ..AccessibilityValue::default()
                    }))
                    .accessibility_actions(vec![action("pin", Some("Pin"))])
                    .on_accessibility_action(|name: &str| {
                        HEARD.with(|h| h.borrow_mut().push(format!("given {name}")))
                    })
                    .focusable(false)
                    .accessibility_active_descendant(Some(row))
                    .accessibility_controls(Some(list)),
                _ => acts,
            }
        }))
        .child(
            view()
                .label("list")
                .element_ref(&list)
                .child(view().label("row").element_ref(&row)),
        )
}

/// The view props node `id` has.
fn props_of(c: &Core<FakeEngine>, id: NodeId) -> crate::ViewProps {
    c.nodes[c.key(id).unwrap() as usize]
        .props
        .as_deref()
        .cloned()
        .unwrap_or_default()
}

/// The id of the view labeled `label`.
fn labeled(c: &Core<FakeEngine>, label: &str) -> NodeId {
    c.nodes
        .iter()
        .find(|(_, n)| {
            n.props
                .as_deref()
                .is_some_and(|p| p.accessibility.label.as_deref() == Some(label))
        })
        .map(|(_, n)| n.id)
        .unwrap_or_else(|| panic!("no view labeled {label}"))
}

fn perform(c: &mut Core<FakeEngine>, id: NodeId, name: &str) {
    c.component_event(
        id,
        EventKind::AccessibilityAction,
        &EventPayload::Map(vec![("actionName", PayloadValue::Str(name.into()))]),
    );
}

fn set_step(c: &mut Core<FakeEngine>, to: u8) {
    let step = STEP.with(Cell::get).unwrap();
    let _entered = c.components.runtime.enter();
    step.set(to);
}

#[test]
fn host_attributes_given_a_component_go_on_its_roots_node_and_go_back() {
    heard();
    let mut c = core();
    c.mount_root(&Root::new::<Gives>(|| ()));
    c.commit().unwrap();
    let root = labeled(&c, "acts");
    let a11y = props_of(&c, root).accessibility;
    assert_eq!(a11y.description.as_deref(), Some("given"));
    assert_eq!(a11y.value.and_then(|v| v.text).as_deref(), Some("3 of 5"));
    // The root's own actions, then the ones given it.
    assert_eq!(
        a11y.actions,
        [action("activate", None), action("pin", Some("Pin"))]
    );
    assert_eq!(a11y.active_descendant, Some(labeled(&c, "row")));
    assert_eq!(a11y.controls, Some(labeled(&c, "list")));
    assert_eq!(props_of(&c, root).focusable, Some(false));
    // The root's listener hears an action, then the one given it.
    perform(&mut c, root, "pin");
    assert_eq!(heard(), ["own pin", "given pin"]);

    // Given none: the root's own come back.
    set_step(&mut c, 1);
    c.commit().unwrap();
    let root = labeled(&c, "acts");
    let props = props_of(&c, root);
    assert_eq!(props.accessibility.description.as_deref(), Some("own"));
    assert_eq!(props.accessibility.value, None);
    assert_eq!(props.accessibility.actions, [action("activate", None)]);
    assert_eq!(props.accessibility.active_descendant, None);
    assert_eq!(props.accessibility.controls, None);
    assert_eq!(props.focusable, None);
    perform(&mut c, root, "activate");
    assert_eq!(heard(), ["own activate"]);
}

/// [`Acts`] as the root of a view that gives it attributes of its own.
#[component]
fn Wraps() -> impl IntoElement {
    acts()
        .accessibility_description("inner")
        .accessibility_actions(vec![
            action("pin", Some("Pin")),
            action("copy", Some("Copy")),
        ])
        .focusable(true)
}

/// [`Wraps`] given attributes over the ones it gives its root.
#[component]
fn Outer() -> impl IntoElement {
    view().child(
        wraps()
            .accessibility_description("outer")
            .accessibility_actions(vec![action("pin", Some("Pin it"))])
            .focusable(false),
    )
}

#[test]
fn along_a_chain_of_components_the_outer_attributes_win_and_actions_add_up() {
    let mut c = core();
    c.mount_root(&Root::new::<Outer>(|| ()));
    c.commit().unwrap();
    let props = props_of(&c, labeled(&c, "acts"));
    assert_eq!(props.accessibility.description.as_deref(), Some("outer"));
    assert_eq!(props.focusable, Some(false));
    assert_eq!(
        props.accessibility.actions,
        [
            action("activate", None),
            action("pin", Some("Pin it")),
            action("copy", Some("Copy")),
        ]
    );
}

/// [`Acts`] with a tooltip while the step is 0, none after.
#[component]
fn Hints() -> impl IntoElement {
    let step = signal(0u8);
    STEP.with(|s| s.set(Some(step)));
    view()
        .mt(px(100.0))
        .child(dynamic(move || match step.get() {
            0 => acts().tooltip(text("Pins it")).into_element(),
            _ => acts().into_element(),
        }))
}

#[test]
fn a_tooltip_given_a_component_shows_on_its_root() {
    let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let mut c = core();
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::Linux,
        idiom: crate::platform::Idiom::Desktop,
        ..crate::element::Environment::default()
    });
    c.mount_root(&Root::new::<Hints>(|| ()));
    let batch = c.commit().unwrap();
    assert!(texts_of(&batch).is_empty(), "{:?}", texts_of(&batch));
    let root = labeled(&c, "acts");
    // The hint overlay the element is made of is the tooltip itself, in
    // the root's node.
    let made = c.overlay_state.tooltips[&root];
    let key = c.key(made.overlay).unwrap();
    assert_eq!(c.nodes[c.nodes[key as usize].parent as usize].id, root);

    c.component_event(
        root,
        EventKind::MouseEnter,
        &EventPayload::Mouse(crate::MouseEvent::default()),
    );
    clock.advance_to(crate::time::now() + Duration::from_millis(500));
    c.run_component_tasks();
    let batch = c.commit().unwrap();
    assert_eq!(texts_of(&batch), ["Pins it"]);

    // Given none: it goes with its nodes.
    set_step(&mut c, 1);
    c.commit().unwrap();
    let root = labeled(&c, "acts");
    assert!(!c.overlay_state.tooltips.contains_key(&root));
    assert!(
        c.key(made.overlay).is_err(),
        "the tooltip's nodes are released"
    );
}

/// [`Acts`] given what screen readers call it.
#[component]
fn Names() -> impl IntoElement {
    view().child(acts().accessibility_label("Error. Try again later"))
}

#[test]
fn a_label_given_a_component_names_its_root() {
    let mut c = core();
    c.mount_root(&Root::new::<Names>(|| ()));
    c.commit().unwrap();
    // The root's own node (its own description), named as given.
    let root = labeled(&c, "Error. Try again later");
    assert_eq!(
        props_of(&c, root).accessibility.description.as_deref(),
        Some("own")
    );
    assert!(
        !c.nodes
            .iter()
            .any(|(_, n)| n
                .props
                .as_deref()
                .is_some_and(|p| p.accessibility.label.as_deref() == Some("acts"))),
        "the root's own label gives way"
    );
}
