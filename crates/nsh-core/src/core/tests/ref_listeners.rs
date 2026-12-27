//! A listener a ref adds to its element for a while
//! ([`ElementRef::listen_mouse_move`]).

use super::*;
use crate::{element::Root, prelude::*};

thread_local! {
    static ON: Cell<Option<Signal<bool>>> = const { Cell::new(None) };
    static ADDED: Cell<u32> = const { Cell::new(0) };
    static OWN: Cell<u32> = const { Cell::new(0) };
}

fn listen_while_on(own: bool) -> impl IntoElement {
    let on = signal(false);
    ON.set(Some(on));
    let target = element_ref();
    effect(move || {
        if on.get() {
            target.listen_mouse_move(|_| ADDED.set(ADDED.get() + 1));
        }
    });
    let v = view().element_ref(&target);
    if own {
        v.on_mouse_move(|_: &crate::MouseEvent| OWN.set(OWN.get() + 1))
    } else {
        v
    }
}

#[component]
fn Plain() -> impl IntoElement {
    listen_while_on(false)
}

#[component]
fn Listening() -> impl IntoElement {
    listen_while_on(true)
}

#[test]
fn a_node_listens_for_a_ref_only_while_it_asks() {
    for (root, own) in [
        (Root::of::<Plain>(), false),
        (Root::of::<Listening>(), true),
    ] {
        ADDED.set(0);
        OWN.set(0);
        let mut c = core();
        c.mount_root(&root);
        let host = super::views::root_host(&c.commit().unwrap());
        let mouse = EventPayload::Mouse(crate::MouseEvent::default());
        for (on, added) in [(false, 0), (true, 1), (false, 1), (true, 2)] {
            {
                let _entered = c.components.runtime.enter();
                ON.get().unwrap().set(on);
            }
            c.commit();
            let key = c.key(host).unwrap();
            let listens = c.nodes[key as usize].events.contains(EventKind::MouseMove);
            assert_eq!(listens, on || own);
            c.component_event(host, EventKind::MouseMove, &mouse);
            assert_eq!(ADDED.get(), added);
        }
        assert_eq!(OWN.get(), if own { 4 } else { 0 });
    }
}

thread_local! {
    static TWO: Cell<Option<[Signal<bool>; 2]>> = const { Cell::new(None) };
}

#[component]
fn TwoRefs() -> impl IntoElement {
    let on = [signal(false), signal(false)];
    TWO.set(Some(on));
    let target = element_ref();
    for on in on {
        effect(move || {
            if on.get() {
                target.listen_mouse_move(|_| ADDED.set(ADDED.get() + 1));
            }
        });
    }
    view().element_ref(&target)
}

#[test]
fn a_node_listens_until_the_last_ref_stops_whichever_it_is() {
    for first in [0, 1] {
        ADDED.set(0);
        let mut c = core();
        c.mount_root(&Root::of::<TwoRefs>());
        let host = super::views::root_host(&c.commit().unwrap());
        let mouse = EventPayload::Mouse(crate::MouseEvent::default());
        let second = 1 - first;
        for (i, on, listens, added) in [
            (first, true, true, 1),
            (second, true, true, 3),
            (first, false, true, 4),
            (second, false, false, 4),
        ] {
            {
                let _entered = c.components.runtime.enter();
                TWO.get().unwrap()[i].set(on);
            }
            c.commit();
            let key = c.key(host).unwrap();
            let events = &c.nodes[key as usize].events;
            assert_eq!(events.contains(EventKind::MouseMove), listens);
            c.component_event(host, EventKind::MouseMove, &mouse);
            assert_eq!(ADDED.get(), added);
        }
        assert!(c.components.ref_listening.is_empty());
    }
}
