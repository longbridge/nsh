//! Components whose roots are texts, inputs or overlays leave the views
//! around them read and focused in the order they are drawn in.

use nsh_core::{
    element::{Children, input, overlay},
    platform::{Idiom, Os},
    prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[derive(Clone, PartialEq, Props)]
struct GroupProps {
    children: Children,
}

/// Places its children: their components' views are made in order.
#[component]
fn Group(props: GroupProps) -> impl IntoElement {
    view().child(props.children)
}

#[derive(Clone, PartialEq, Props)]
struct NamedProps {
    name: Prop<SharedString>,
}

/// A component whose root is a text.
#[component]
fn Line(props: NamedProps) -> impl IntoElement {
    text(move || props.name.get())
}

/// A component whose root is an input, which says it has the focus.
#[component]
fn Entry(props: NamedProps) -> impl IntoElement {
    let focused = use_context::<Signal<SharedString>>().unwrap();
    input().on_focus(move || focused.set(props.name.get_untracked()))
}

/// A component whose root leaves its place in the group.
#[component]
fn Tip() -> impl IntoElement {
    overlay()
        .hint(std::time::Duration::from_millis(500))
        .child(text("tip"))
}

#[component]
fn Lines() -> impl IntoElement {
    group()
        .child(line().name("one"))
        .child(line().name("two"))
        .child(tip())
        .child(line().name("three"))
        .child(view().child(text("four")))
}

/// Shows a [`Tip`], then a text before it.
#[component]
fn Opened() -> impl IntoElement {
    let (line, hint) = (signal(false), signal(false));
    view()
        .child(when(move || line.get(), || text("one")))
        .child(when(move || hint.get(), tip))
        .child(
            view()
                .test_id("open")
                .on_press(move || {
                    hint.set(true);
                    line.set(true);
                })
                .child(text("two")),
        )
}

#[component]
fn Entries() -> impl IntoElement {
    let focused = signal(SharedString::default());
    provide_context(focused);
    view()
        .child(text(move || format!("focused {}", focused.get())))
        .child(
            group()
                .child(entry().name("one"))
                .child(entry().name("two"))
                .child(view().child(entry().name("three"))),
        )
}

fn open<C: Component<Props = ()>>() -> Headless {
    let mut config = EngineConfig::new(nsh_testing::windowed_root::<C>());
    config.environment.os = Os::MacOs;
    config.environment.idiom = Idiom::Desktop;
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app
}

#[test]
fn components_with_a_text_root_are_read_in_order() {
    let app = open::<Lines>();
    assert_eq!(app.screen().texts(), ["one", "two", "three", "four"]);
}

#[test]
fn a_component_that_leaves_its_place_leaves_the_views_before_it_there() {
    let mut app = open::<Opened>();
    app.press("id:open").unwrap();
    assert_eq!(app.screen().texts(), ["one", "two"]);
}

#[test]
fn tab_goes_through_components_with_an_input_root_in_order() {
    let mut app = open::<Entries>();
    for name in ["one", "two", "three"] {
        app.press_key("Tab").unwrap();
        assert!(
            app.shows(&format!("focused {name}")),
            "{:?}",
            app.screen().texts()
        );
    }
}
