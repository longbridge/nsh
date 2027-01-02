use super::*;

#[test]
fn a_listeners_task_leaves_the_app_idle_and_started_work_does_not() {
    use crate::element::{RustCall, RustOp, listener_task, started_task};
    let task = |start| {
        Op::Rust(RustOp {
            call: 0,
            run: RustCall::Task(start),
        })
    };
    let mut c = core();
    // A listener's loop (`CallCx::listen`, as `Storage.on("change")` and
    // `UrlScheme.on` start), waiting for events for the VM's life.
    c.apply(task(listener_task(std::future::pending())))
        .unwrap();
    assert!(!c.async_calls_pending());
    // Work `CallCx::start` started (a process's output, a sound playing)
    // keeps the app busy until it ends, though no promise waits for it.
    c.apply(task(started_task(std::future::pending()))).unwrap();
    assert!(c.async_calls_pending());
    // A listener's start run outside the core leaves its mark; the next
    // task the core starts is not taken for a listener's.
    let mut c = core();
    drop(listener_task(std::future::pending())());
    c.apply(task(started_task(std::future::pending()))).unwrap();
    assert!(c.async_calls_pending());
}

#[test]
fn events_and_errors() {
    let mut c = core();
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
            Op::Listen {
                id: 2,
                event: EventKind::Press,
                enabled: true,
            },
        ],
    );
    let batch = c.commit().unwrap();
    assert!(batch.items.iter().any(
        |i| matches!(i, MountItem::Events { id: 2, events } if events.contains(EventKind::Press))
    ));
    assert_eq!(
        c.apply(Op::Create {
            id: 2,
            tag: Tag::View
        }),
        Err(ApplyError::DuplicateNode(2))
    );
    assert_eq!(
        c.apply(Op::Insert {
            parent: 2,
            child: ROOT_ID,
            before: None
        }),
        Err(ApplyError::Cycle(1))
    );
}

#[test]
fn pointer_and_terminal_restyle_natively() {
    let mut c = core();
    view_with_classes(
        &mut c,
        2,
        "bg-white pointer-fine:bg-black terminal:bg-red-500",
    );
    let background = |batch: &MountBatch| view_style_of(batch, 2).map(|s| s.background_color);
    assert_eq!(background(&c.commit().unwrap()), Some(Color(0xffff_ffff)));
    c.set_class_environment(crate::tailwind::ClassEnvironment {
        pointer: crate::tailwind::Pointer::Fine,
        ..Default::default()
    });
    assert_eq!(background(&c.commit().unwrap()), Some(Color(0x0000_00ff)));
    c.set_class_environment(crate::tailwind::ClassEnvironment {
        pointer: crate::tailwind::Pointer::Fine,
        terminal: true,
        ..Default::default()
    });
    let red = background(&c.commit().unwrap()).unwrap();
    assert_ne!(red, Color(0x0000_00ff));
}

#[test]
fn press_and_group_states() {
    let mut c = core();
    view_with_classes(&mut c, 2, "group bg-white active:bg-zinc-200");
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 3,
                tag: Tag::View,
            },
            class_op(3, "h-4 opacity-100 group-active:opacity-50"),
            Op::Insert {
                parent: 2,
                child: 3,
                before: None,
            },
        ],
    );
    let batch = c.commit().unwrap();
    // The platform is asked to report the group's presses.
    assert!(batch.items.iter().any(|i| matches!(i, MountItem::TrackStates { id: 2, states } if states & crate::tailwind::state::PRESSED != 0)));
    c.set_states(2, crate::tailwind::state::PRESSED);
    let batch = c.commit().unwrap();
    assert_eq!(
        view_style_of(&batch, 2).unwrap().background_color,
        Color(0xe4e4_e7ff)
    );
    assert_eq!(view_style_of(&batch, 3).unwrap().opacity, 0.5);
    c.set_states(2, 0);
    let batch = c.commit().unwrap();
    assert_eq!(view_style_of(&batch, 3).unwrap().opacity, 1.0);
}

#[test]
fn a_part_shows_its_groups_press() {
    use crate::tailwind::state::PRESSED;
    // A switch held down: its thumb stretches (`active:w-5`) wherever the
    // press went down on it; a view inside it that is no part does not.
    let mut c = core();
    view_with_classes(&mut c, 2, "group/held flex-row items-start");
    let child = |id, classes| {
        vec![
            Op::Create { id, tag: Tag::View },
            class_op(id, classes),
            Op::Insert {
                parent: 2,
                child: id,
                before: None,
            },
        ]
    };
    let mut ops = child(3, "h-4 w-4 active:w-5 transition-all duration-200");
    ops.push(Op::SetProp {
        id: 3,
        prop: Prop::ProjectedActive(Some("held")),
    });
    ops.extend(child(4, "h-4 w-4 active:w-5"));
    ops.extend(child(5, "h-4 w-4 active:w-5"));
    ops.push(Op::SetProp {
        id: 5,
        prop: Prop::ProjectedActive(Some("elsewhere")),
    });
    apply(&mut c, ops);
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 3).unwrap().size.width.0, 16.0);
    // The group's press is reported: it tracks it.
    assert!(
        batch.items.iter().any(
            |i| matches!(i, MountItem::TrackStates { id: 2, states } if states & PRESSED != 0)
        )
    );
    c.set_states(2, PRESSED);
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 3).unwrap().size.width.0, 20.0);
    // Pushed along, their own size.
    assert_eq!(frame_of(&batch, 4).unwrap().size.width.0, 16.0);
    assert_eq!(frame_of(&batch, 5).unwrap().size.width.0, 16.0);
    // Layout changes at once, `transition-all` or not, as for any state.
    assert!(
        !batch
            .items
            .iter()
            .any(|i| matches!(i, MountItem::LayoutAnimation(_)))
    );
    assert_eq!(frame_of(&batch, 4).unwrap().origin.x.0, 20.0);
    // Released: back to its own size.
    c.set_states(2, 0);
    let batch = c.commit().unwrap();
    assert_eq!(frame_of(&batch, 3).unwrap().size.width.0, 16.0);
    // No longer a part: the group's press is not its own.
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 3,
            prop: Prop::ProjectedActive(None),
        }],
    );
    c.commit();
    c.set_states(2, PRESSED);
    let batch = c.commit();
    assert!(batch.is_none_or(|b| frame_of(&b, 3).is_none()));
}

#[test]
fn a_cancelled_press_resets_active_and_drops_its_release() {
    let mut c = core();
    view_with_classes(&mut c, 2, "bg-white active:bg-zinc-200");
    c.commit().unwrap();
    c.set_states(2, crate::tailwind::state::PRESSED);
    let batch = c.commit().unwrap();
    assert_eq!(
        view_style_of(&batch, 2).unwrap().background_color,
        Color(0xe4e4_e7ff)
    );
    apply(
        &mut c,
        vec![Op::Command {
            id: 2,
            command: Command::CancelPress,
        }],
    );
    let batch = c.commit().unwrap();
    // Never reaches the platform; the active styles reset at once.
    assert!(!batch.items.iter().any(|i| matches!(
        i,
        MountItem::Command {
            command: Command::CancelPress,
            ..
        }
    )));
    assert_eq!(
        view_style_of(&batch, 2).unwrap().background_color,
        Color(0xffff_ffff)
    );
    // The platform still reporting it pressed changes nothing.
    c.set_states(2, crate::tailwind::state::PRESSED);
    assert!(c.commit().is_none_or(|b| view_style_of(&b, 2).is_none()));
    // Its release reaches no one (JS included); the next press does.
    assert!(c.component_event(2, EventKind::PressUp, &EventPayload::None));
    assert!(c.component_event(2, EventKind::Press, &EventPayload::None));
    assert!(!c.component_event(2, EventKind::PressDown, &EventPayload::None));
    assert!(!c.component_event(2, EventKind::PressUp, &EventPayload::None));
    assert!(!c.component_event(2, EventKind::Press, &EventPayload::None));
}

#[test]
fn a_press_is_cancelled_after_other_nodes_were_freed() {
    let mut c = core();
    // Nodes made and freed before the pressed one leave vacant keys below
    // its own.
    view_with_classes(&mut c, 2, "bg-white");
    view_with_classes(&mut c, 4, "bg-white");
    view_with_classes(&mut c, 6, "bg-white active:bg-zinc-200");
    c.commit().unwrap();
    apply(
        &mut c,
        vec![
            Op::Remove {
                parent: ROOT_ID,
                child: 2,
            },
            Op::Release { id: 2 },
            Op::Remove {
                parent: ROOT_ID,
                child: 4,
            },
            Op::Release { id: 4 },
        ],
    );
    c.commit();
    c.set_states(6, crate::tailwind::state::PRESSED);
    c.commit().unwrap();
    apply(
        &mut c,
        vec![Op::Command {
            id: 6,
            command: Command::CancelPress,
        }],
    );
    let batch = c.commit().unwrap();
    assert_eq!(
        view_style_of(&batch, 6).unwrap().background_color,
        Color(0xffff_ffff)
    );
}

#[test]
fn release_states_after_holds_pressed_across_touch_end_hover_and_cancellation() {
    use std::time::Duration;

    use crate::{
        core::touch::Side,
        tailwind::{ClassEnvironment, state},
    };
    let mut c = core();
    view_with_classes(&mut c, 2, "bg-white hover:opacity-90 active:bg-zinc-200");
    c.commit().unwrap();

    // 1. A same-turn tap grants and releases a component responder
    //    right before `release_states_after` schedules the 64 ms impulse.
    c.set_states(2, state::PRESSED);
    c.hold_pressed(Side::Rust, Some(2));
    c.hold_pressed(Side::Rust, None);
    c.release_states_after(2, 0, Duration::from_millis(64));

    let due = c.next_state_timer().expect("impulse deadline scheduled");
    let style = view_style_of(&c.commit().unwrap(), 2).unwrap();
    assert_eq!(style.background_color, Color(0xe4e4_e7ff));

    // Concurrent hover update (`Surface::revisit`) and a late responder release
    // keep the `PRESSED` impulse alive while updating `HOVERED`.
    c.set_states(2, state::HOVERED);
    c.hold_pressed(Side::Rust, Some(2));
    c.hold_pressed(Side::Rust, None);
    assert_eq!(c.next_state_timer(), Some(due));
    let style = view_style_of(&c.commit().unwrap(), 2).unwrap();
    assert_eq!(style.opacity, 0.9);
    assert_eq!(style.background_color, Color(0xe4e4_e7ff));

    // Not expired before `due`; expires at `due`, keeping `HOVERED`.
    assert!(!c.expire_state_timers(due - Duration::from_millis(1)));
    assert_eq!(c.next_state_timer(), Some(due));
    assert!(c.expire_state_timers(due));
    assert_eq!(c.next_state_timer(), None);
    let style = view_style_of(&c.commit().unwrap(), 2).unwrap();
    assert_eq!(style.opacity, 0.9);
    assert_eq!(style.background_color, Color(0xffff_ffff));

    // 2. `Command::CancelPress` clears an active impulse immediately and rejects
    //    any post-cancel `release_states_after` until the next press begins.
    c.set_states(2, state::HOVERED | state::PRESSED);
    c.release_states_after(2, state::HOVERED, Duration::from_millis(64));
    assert!(c.next_state_timer().is_some());
    assert_eq!(
        view_style_of(&c.commit().unwrap(), 2)
            .unwrap()
            .background_color,
        Color(0xe4e4_e7ff)
    );
    apply(
        &mut c,
        vec![Op::Command {
            id: 2,
            command: Command::CancelPress,
        }],
    );
    assert_eq!(c.next_state_timer(), None);
    assert_eq!(
        view_style_of(&c.commit().unwrap(), 2)
            .unwrap()
            .background_color,
        Color(0xffff_ffff)
    );
    c.release_states_after(2, state::HOVERED, Duration::from_millis(64));
    assert_eq!(c.next_state_timer(), None);
    assert!(c.commit().is_none_or(|b| view_style_of(&b, 2).is_none()));

    // Clear cancellation with a new press, then verify `reduce_motion` flushes impulses.
    let _ = c.component_event(2, EventKind::PressUp, &EventPayload::None);
    let _ = c.component_event(2, EventKind::Press, &EventPayload::None);
    assert!(!c.component_event(2, EventKind::PressDown, &EventPayload::None));
    // 3. Explicit immediate release (`Duration::ZERO`) cancels any pending
    //    impulse on that node and clears `PRESSED` right away.
    c.set_states(2, state::PRESSED);
    c.release_states_after(2, 0, Duration::from_millis(64));
    assert!(c.next_state_timer().is_some());
    assert_eq!(
        view_style_of(&c.commit().unwrap(), 2)
            .unwrap()
            .background_color,
        Color(0xe4e4_e7ff)
    );
    c.release_states_after(2, 0, Duration::ZERO);
    assert_eq!(c.next_state_timer(), None);
    assert_eq!(
        view_style_of(&c.commit().unwrap(), 2)
            .unwrap()
            .background_color,
        Color(0xffff_ffff)
    );

    // 4. `reduce_motion` flushes any active impulses immediately.
    c.set_states(2, state::PRESSED);
    c.release_states_after(2, 0, Duration::from_millis(64));
    assert!(c.next_state_timer().is_some());
    c.commit().unwrap();
    c.set_class_environment(ClassEnvironment {
        reduce_motion: true,
        ..Default::default()
    });
    assert_eq!(c.next_state_timer(), None);
    assert_eq!(
        view_style_of(&c.commit().unwrap(), 2)
            .unwrap()
            .background_color,
        Color(0xffff_ffff)
    );
}

#[test]
fn a_part_that_is_a_group_passes_its_groups_press_on() {
    use crate::tailwind::state::PRESSED;
    // A control's part shows the control's press (`ProjectedActive`) and
    // is a group of its own: the views inside it reading its
    // `group-active:` follow the control's press.
    let mut c = core();
    view_with_classes(&mut c, 2, "group/held");
    views_in(
        &mut c,
        &[
            (3, 2, "group/inner h-8"),
            (4, 3, "h-4 opacity-100 group-active/inner:opacity-50"),
        ],
    );
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 3,
            prop: Prop::ProjectedActive(Some("held")),
        }],
    );
    c.commit().unwrap();
    c.set_states(2, PRESSED);
    let batch = c.commit();
    assert_eq!(opacity_of(&batch, 4), Some(0.5));
    c.set_states(2, 0);
    let batch = c.commit();
    assert_eq!(opacity_of(&batch, 4), Some(1.0));
    c.assert_group_readers_counted();
}

#[test]
fn a_part_meeting_a_pressed_control_shows_its_press() {
    use crate::tailwind::state::PRESSED;
    // A part (`active:`) joins a control already pressed: it shows the
    // press, then the release.
    let part = "h-8 opacity-100 active:opacity-75";
    let mut c = pressed_control();
    part_joins(&mut c, part, "h-4", true);
    let batch = c.commit();
    assert_eq!(opacity_of(&batch, 3), Some(0.75));
    c.set_states(2, 0);
    let batch = c.commit();
    assert_eq!(opacity_of(&batch, 3), Some(1.0));
    // It leaves the pressed control, then comes back after its release.
    let mut c = pressed_control();
    part_joins(&mut c, part, "h-4", true);
    c.commit();
    apply(
        &mut c,
        vec![Op::Insert {
            parent: 5,
            child: 3,
            before: None,
        }],
    );
    let batch = c.commit();
    assert_eq!(opacity_of(&batch, 3), Some(1.0), "left");
    c.set_states(2, 0);
    c.commit();
    apply(
        &mut c,
        vec![Op::Insert {
            parent: 2,
            child: 3,
            before: None,
        }],
    );
    c.commit();
    c.set_states(2, PRESSED);
    let batch = c.commit();
    assert_eq!(opacity_of(&batch, 3), Some(0.75), "pressed again");
    c.set_states(2, 0);
    let batch = c.commit();
    assert_eq!(opacity_of(&batch, 3), Some(1.0), "released again");
    c.assert_group_readers_counted();
}

#[test]
fn a_groups_first_hover_gives_it_no_rare_parts() {
    use crate::tailwind::state::HOVERED;
    // The rows of a list, each a `group`: the pointer passing over them
    // hovers each for the first time, which must not allocate per row.
    let mut c = core();
    view_with_classes(&mut c, 2, "h-full");
    let rows = 20;
    let mut views = Vec::new();
    for i in 0..rows {
        views.push((100 + 2 * i, 2, "group h-4"));
        views.push((
            101 + 2 * i,
            100 + 2 * i,
            "h-2 opacity-100 group-hover:opacity-50",
        ));
    }
    views_in(&mut c, &views);
    c.commit().unwrap();
    for i in 0..rows {
        let row = 100 + 2 * i;
        c.set_states(row, HOVERED);
        let batch = c.commit();
        assert_eq!(opacity_of(&batch, row + 1), Some(0.5));
        c.set_states(row, 0);
        let batch = c.commit();
        assert_eq!(opacity_of(&batch, row + 1), Some(1.0));
        let key = c.key(row).unwrap();
        assert!(c.nodes[key as usize].rare.is_none(), "row {row}");
    }
}

#[test]
fn pointer_events_classes_inherit_as_in_css() {
    use crate::props::PointerEvents as P;
    let mut c = core();
    // 2 none { 3 { 4 }, 5 auto { 6 } }
    view_with_classes(&mut c, 2, "pointer-events-none");
    let mut ops = Vec::new();
    for (id, parent, classes) in [
        (3, 2, "p-1"),
        (4, 3, "p-1"),
        (5, 2, "pointer-events-auto"),
        (6, 5, "p-1"),
    ] {
        ops.extend([
            Op::Create { id, tag: Tag::View },
            class_op(id, classes),
            Op::Insert {
                parent,
                child: id,
                before: None,
            },
        ]);
    }
    apply(&mut c, ops);
    let batch = c.commit().unwrap();
    let pointer = |batch: &MountBatch, id| {
        batch.items.iter().rev().find_map(|i| match i {
            MountItem::ViewProps { id: i, props } if *i == id => Some(props.pointer_events),
            _ => None,
        })
    };
    // 2 lets touches through to 5, which takes them; 3 is no target, and
    // blocks 4.
    assert_eq!(pointer(&batch, 2), Some(P::BoxNone));
    assert_eq!(pointer(&batch, 3), Some(P::None));
    assert_eq!(pointer(&batch, 4), None);
    assert_eq!(pointer(&batch, 5), None);
    assert_eq!(pointer(&batch, 6), None);
    // Without the `auto`, 2 blocks the whole subtree.
    c.apply(class_op(5, "p-1")).unwrap();
    let batch = c.commit().unwrap();
    assert_eq!(pointer(&batch, 2), Some(P::None));
    assert_eq!(pointer(&batch, 3), Some(P::Auto));
    // An `auto` moved in brings `box-none` back; moved out, `none`.
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 7,
                tag: Tag::View,
            },
            class_op(7, "pointer-events-auto"),
            Op::Insert {
                parent: 4,
                child: 7,
                before: None,
            },
        ],
    );
    let batch = c.commit().unwrap();
    assert_eq!(pointer(&batch, 2), Some(P::BoxNone));
    assert_eq!(pointer(&batch, 3), Some(P::BoxNone));
    assert_eq!(pointer(&batch, 4), Some(P::BoxNone));
    assert_eq!(pointer(&batch, 5), Some(P::None));
    c.apply(Op::Remove {
        parent: 4,
        child: 7,
    })
    .unwrap();
    let batch = c.commit().unwrap();
    assert_eq!(pointer(&batch, 2), Some(P::None));
    assert_eq!(pointer(&batch, 4), Some(P::Auto));
    // The core's own `pointerEvents` (a tooltip's overlay) keeps React
    // Native's meaning, and wins.
    c.apply(Op::SetProp {
        id: 2,
        prop: Prop::PointerEvents(P::BoxOnly),
    })
    .unwrap();
    let batch = c.commit().unwrap();
    assert_eq!(pointer(&batch, 2), Some(P::BoxOnly));
}

#[test]
fn pointer_events_box_none_class_applies_to_the_view_alone() {
    use crate::props::PointerEvents as P;
    let mut c = core();
    // 2 box-none { 3 }, 6 none { 7 box-none { 8 } }
    view_with_classes(&mut c, 2, "pointer-events-box-none");
    view_with_classes(&mut c, 6, "pointer-events-none");
    let mut ops = Vec::new();
    for (id, parent, classes) in [
        (3, 2, "p-1"),
        (7, 6, "pointer-events-box-none"),
        (8, 7, "p-1"),
    ] {
        ops.extend([
            Op::Create { id, tag: Tag::View },
            class_op(id, classes),
            Op::Insert {
                parent,
                child: id,
                before: None,
            },
        ]);
    }
    apply(&mut c, ops);
    let batch = c.commit().unwrap();
    let pointer = |batch: &MountBatch, id| {
        batch.items.iter().rev().find_map(|i| match i {
            MountItem::ViewProps { id: i, props } if *i == id => Some(props.pointer_events),
            _ => None,
        })
    };
    // `box-none` is not inherited by children.
    assert_eq!(pointer(&batch, 2), Some(P::BoxNone));
    assert_eq!(pointer(&batch, 3), None);
    // Inside `pointer-events-none`, `pointer-events-box-none` opens the
    // ancestor to `box-none` so touches can reach 8 through 6 and 7.
    assert_eq!(pointer(&batch, 6), Some(P::BoxNone));
    assert_eq!(pointer(&batch, 7), Some(P::BoxNone));
    assert_eq!(pointer(&batch, 8), None);
    // Clearing 7's class returns 6 to `none`.
    c.apply(class_op(7, "p-1")).unwrap();
    let batch = c.commit().unwrap();
    assert_eq!(pointer(&batch, 6), Some(P::None));
    assert_eq!(pointer(&batch, 7), Some(P::Auto));
    // An explicit `Prop::PointerEvents` still wins over the class.
    c.apply(Op::SetProp {
        id: 2,
        prop: Prop::PointerEvents(P::None),
    })
    .unwrap();
    let batch = c.commit().unwrap();
    assert_eq!(pointer(&batch, 2), Some(P::None));
}

/// A view made in a later round than its `pointer-events` was worked out
/// (one styled before it joins the tree) still mounts it: a layer that
/// lets touches through would otherwise take them all.
#[test]
fn pointer_events_reach_a_view_made_after_they_were_worked_out() {
    use crate::props::PointerEvents as P;
    let mut c = core();
    view_with_classes(&mut c, 2, "p-1");
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 4,
                tag: Tag::View,
            },
            style_op(4, &[("pointerEvents", StyleValue::Str("box-none"))]),
        ],
    );
    c.commit().unwrap();
    apply(
        &mut c,
        vec![Op::Insert {
            parent: 2,
            child: 4,
            before: None,
        }],
    );
    let batch = c.commit().unwrap();
    let pointer = batch.items.iter().rev().find_map(|i| match i {
        MountItem::ViewProps { id: 4, props } => Some(props.pointer_events),
        _ => None,
    });
    assert_eq!(pointer, Some(P::BoxNone));
}

#[test]
fn pointer_events_regions_are_worked_out_once_a_round_with_the_tree_it_left() {
    use crate::props::PointerEvents as P;
    let mut c = core();
    // 2 none { 3, 4 auto }, 5 beside it.
    view_with_classes(&mut c, 2, "pointer-events-none");
    view_with_classes(&mut c, 5, "p-1");
    for (id, classes) in [(3, "p-1"), (4, "pointer-events-auto")] {
        apply(
            &mut c,
            vec![
                Op::Create { id, tag: Tag::View },
                class_op(id, classes),
                Op::Insert {
                    parent: 2,
                    child: id,
                    before: None,
                },
            ],
        );
    }
    let batch = c.commit().unwrap();
    let pointer = |batch: &MountBatch, id| {
        batch.items.iter().rev().find_map(|i| match i {
            MountItem::ViewProps { id: i, props } if *i == id => Some(props.pointer_events),
            _ => None,
        })
    };
    assert_eq!(pointer(&batch, 2), Some(P::BoxNone));
    assert_eq!(pointer(&batch, 3), Some(P::None));
    // In one round: 3 moves out of the region, its `auto` (4) is
    // released, and many views come into the region (worked out with the
    // region once).
    let mut ops = vec![
        Op::Remove {
            parent: 2,
            child: 3,
        },
        Op::Insert {
            parent: 5,
            child: 3,
            before: None,
        },
        Op::Remove {
            parent: 2,
            child: 4,
        },
        Op::Release { id: 4 },
    ];
    for id in (100..400).step_by(2) {
        ops.extend([
            Op::Create { id, tag: Tag::View },
            Op::Insert {
                parent: 2,
                child: id,
                before: None,
            },
        ]);
    }
    apply(&mut c, ops);
    let batch = c.commit().unwrap();
    // Out of the region, 3 takes touches again; without its `auto` the
    // region blocks them all.
    assert_eq!(pointer(&batch, 3), Some(P::Auto));
    assert_eq!(pointer(&batch, 2), Some(P::None));
    // A view moved within the region (out and back in, as a caret moves)
    // stays blocked by it: nothing to mount, never a `none` of its own.
    apply(
        &mut c,
        vec![
            Op::Remove {
                parent: 2,
                child: 100,
            },
            Op::Insert {
                parent: 2,
                child: 100,
                before: None,
            },
        ],
    );
    if let Some(batch) = c.commit() {
        assert_eq!(pointer(&batch, 100), None);
        assert_eq!(pointer(&batch, 2), None);
    }
    // An `auto` in a newcomer lets touches through the region to it.
    c.apply(class_op(398, "pointer-events-auto")).unwrap();
    let batch = c.commit().unwrap();
    assert_eq!(pointer(&batch, 2), Some(P::BoxNone));
}

/// A popup or dialog is hit over the page, not in the view that opens it: a
/// `none` around that view neither reaches its views nor opens to
/// `box-none` for one of them that takes touches (#8598). A `fixed` view
/// inherits, as in CSS.
#[test]
fn pointer_events_none_around_a_popup_does_not_reach_into_it() {
    use crate::props::PointerEvents as P;
    for (tag, fixed) in [
        (Tag::Overlay, false),
        (Tag::Modal, false),
        (Tag::View, true),
    ] {
        let mut c = core();
        // 2 none { 4 popup { 6, 8 auto }, 10 }
        view_with_classes(&mut c, 2, "pointer-events-none");
        let mut ops = Vec::new();
        for (id, parent, tag, classes) in [
            (4, 2, tag, if fixed { "fixed" } else { "p-1" }),
            (6, 4, Tag::View, "p-1"),
            (8, 4, Tag::View, "pointer-events-auto"),
            (10, 2, Tag::View, "p-1"),
        ] {
            ops.extend([
                Op::Create { id, tag },
                class_op(id, classes),
                Op::Insert {
                    parent,
                    child: id,
                    before: None,
                },
            ]);
        }
        apply(&mut c, ops);
        c.commit().unwrap();
        let mounted = |c: &Core<FakeEngine>, id| c.nodes[c.key(id).unwrap() as usize].class_pointer;
        let (around, inside) = if fixed {
            (P::BoxNone, P::None)
        } else {
            (P::None, P::Auto)
        };
        assert_eq!(mounted(&c, 2), around, "{tag:?}");
        assert_eq!(mounted(&c, 6), inside, "{tag:?}");
        assert_eq!(mounted(&c, 8), P::Auto, "{tag:?}");
        // Later changes in it are worked out from the popup on.
        c.apply(class_op(6, "pointer-events-none")).unwrap();
        c.apply(class_op(8, "p-1")).unwrap();
        c.commit().unwrap();
        assert_eq!(mounted(&c, 2), P::None, "{tag:?}");
        // Under a `none` that blocks it, a `fixed` view mounts nothing.
        if !fixed {
            assert_eq!(mounted(&c, 6), P::None, "{tag:?}");
        }
        assert_eq!(mounted(&c, 8), P::Auto, "{tag:?}");
    }
}

/// The native view of a popup opened in a dialog is in the dialog's, so a
/// dialog that is `none` itself lets touches through while one is in it.
#[test]
fn a_dialog_that_takes_no_pointer_lets_it_through_to_its_popups() {
    use crate::props::PointerEvents as P;
    // 2 none { 4 dialog none { 6, 8 popup { 10 } } }
    let mut c = core();
    view_with_classes(&mut c, 2, "pointer-events-none");
    let mut ops = Vec::new();
    for (id, parent, tag, classes) in [
        (4, 2, Tag::Modal, "pointer-events-none"),
        (6, 4, Tag::View, "p-1"),
        (8, 4, Tag::Overlay, "p-1"),
        (10, 8, Tag::View, "p-1"),
    ] {
        ops.extend([
            Op::Create { id, tag },
            class_op(id, classes),
            Op::Insert {
                parent,
                child: id,
                before: None,
            },
        ]);
    }
    apply(&mut c, ops);
    c.commit().unwrap();
    let mounted = |c: &Core<FakeEngine>| {
        [2, 4, 6, 8, 10].map(|id| c.nodes[c.key(id).unwrap() as usize].class_pointer)
    };
    assert_eq!(
        mounted(&c),
        [P::None, P::BoxNone, P::None, P::Auto, P::Auto]
    );
    // Closed, it takes none again.
    c.apply(Op::Remove {
        parent: 4,
        child: 8,
    })
    .unwrap();
    c.commit().unwrap();
    assert_eq!(mounted(&c)[..3], [P::None, P::None, P::Auto]);
}

#[test]
fn a_part_projected_focused_follows_a_press_moving_the_focus() {
    use crate::{
        platform::InputModality,
        tailwind::state::{FOCUS_VISIBLE, FOCUSED},
    };
    // The keyboard's focus shows on a button (2); a press then gives a
    // list (4) the focus, its option (6) at the cursor.
    let mut c = core();
    views(
        &mut c,
        &[
            (2, ROOT_ID, ""),
            (4, ROOT_ID, ""),
            (6, 4, "opacity-50 focus-visible:opacity-100"),
        ],
    );
    c.commit();
    c.set_input_modality(InputModality::Keyboard);
    c.set_states(2, FOCUSED);
    c.commit();
    c.set_input_modality(InputModality::Pointer);
    c.set_states(4, FOCUSED);
    c.set_states(2, 0);
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 6,
            prop: Prop::ProjectedStates(FOCUSED),
        }],
    );
    let batch = c.commit().unwrap();
    assert!(view_style_of(&batch, 6).is_none_or(|s| s.opacity == 0.5));
    let option = c.key(6).unwrap();
    assert_eq!(c.styled_states(option) & FOCUS_VISIBLE, 0);
}

/// Outside a view's `clipPath` a press reaches neither the view nor the
/// views in it: the view under it is pressed (CSS's `clip-path`).
#[test]
fn presses_outside_a_clip_path_pass_through() {
    let mut c = core();
    let listen = |id| Op::Listen {
        id,
        event: EventKind::Press,
        enabled: true,
    };
    let insert = |parent, child| Op::Insert {
        parent,
        child,
        before: None,
    };
    let size = |id| {
        style_op(
            id,
            &[
                ("width", StyleValue::Number(100.0)),
                ("height", StyleValue::Number(100.0)),
            ],
        )
    };
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            Op::Create {
                id: 4,
                tag: Tag::View,
            },
            Op::Create {
                id: 6,
                tag: Tag::View,
            },
            size(2),
            size(4),
            style_op(
                4,
                &[
                    ("position", StyleValue::Str("absolute")),
                    ("clipPath", StyleValue::Str("inset(0 0 50% 50% round 10px)")),
                ],
            ),
            size(6),
            listen(2),
            listen(6),
            insert(4, 6),
            insert(2, 4),
            insert(ROOT_ID, 2),
        ],
    );
    c.commit().unwrap();
    // Inside the clip (the top right quarter): the view in the clipped one.
    assert_eq!(
        c.press_target(2, point(px(75.0), px(25.0))),
        Some(PressTarget::Press(6, point(px(75.0), px(25.0))))
    );
    // Clipped out, and in its rounded corner: the view behind.
    for at in [point(px(25.0), px(75.0)), point(px(51.0), px(1.0))] {
        assert_eq!(c.press_target(2, at), Some(PressTarget::Press(2, at)));
    }
}

/// A press passed on into an element counts the `pointer-events` set in it
/// alone: a `none` around it does not reach the views beside one with a
/// value of its own (#8598), and one in it still does.
#[test]
fn presses_passed_on_count_the_pointer_events_inside_the_element() {
    // 2 none { 4 row { 6, 8 .. { 16 }, 10 none { 12, 14 auto } } }, each 20 wide.
    for beside in ["", "none", "auto", "box-none", "box-only"] {
        let mut c = core();
        view_with_classes(&mut c, 2, "pointer-events-none");
        let mut ops = Vec::new();
        for (id, parent, classes) in [
            (4, 2, "flex-row".to_owned()),
            (6, 4, "w-[20px] h-[20px]".to_owned()),
            (8, 4, {
                let set = match beside {
                    // `box-only` is a value of the style alone.
                    "" | "box-only" => String::new(),
                    value => format!("pointer-events-{value}"),
                };
                format!("w-[20px] h-[20px] {set}")
            }),
            (10, 4, "flex-row pointer-events-none".to_owned()),
            (12, 10, "w-[20px] h-[20px]".to_owned()),
            (14, 10, "w-[20px] h-[20px] pointer-events-auto".to_owned()),
            (16, 8, "w-[20px] h-[20px]".to_owned()),
        ] {
            ops.extend([
                Op::Create { id, tag: Tag::View },
                class_op(id, &classes),
                Op::Insert {
                    parent,
                    child: id,
                    before: None,
                },
            ]);
            if id != 4 {
                ops.push(Op::Listen {
                    id,
                    event: EventKind::Press,
                    enabled: true,
                });
            }
        }
        if beside == "box-only" {
            ops.push(style_op(
                8,
                &[("pointerEvents", StyleValue::Str("box-only"))],
            ));
        }
        apply(&mut c, ops);
        c.commit().unwrap();
        let pressed = |x| {
            c.press_target(4, point(px(x), px(10.0)))
                .map(PressTarget::node)
        };
        assert_eq!(pressed(10.0), Some(6), "beside {beside:?}");
        let takes = match beside {
            "none" => None,
            "box-only" => Some(8),
            _ => Some(16),
        };
        assert_eq!(pressed(30.0), takes, "{beside:?} itself");
        assert_eq!(pressed(50.0), None, "in a `none` of the element's");
        assert_eq!(pressed(70.0), Some(14), "an `auto` in that");
    }
}

/// A press passed on into an element (`ElementRef::press_at`) goes to the
/// innermost view under it that hears presses, in a subtree that takes no
/// pointer itself, and skips views that take none.
#[test]
fn presses_passed_on_reach_the_innermost_pressable_view() {
    use crate::props::PointerEvents;
    let mut c = core();
    let listen = |id| Op::Listen {
        id,
        event: EventKind::Press,
        enabled: true,
    };
    let insert = |parent, child| Op::Insert {
        parent,
        child,
        before: None,
    };
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            Op::Create {
                id: 4,
                tag: Tag::View,
            },
            Op::Create {
                id: 6,
                tag: Tag::View,
            },
            Op::Create {
                id: 8,
                tag: Tag::View,
            },
            style_op(
                2,
                &[
                    ("marginTop", StyleValue::Number(40.0)),
                    ("height", StyleValue::Number(100.0)),
                ],
            ),
            Op::SetProp {
                id: 2,
                prop: Prop::PointerEvents(PointerEvents::None),
            },
            style_op(
                4,
                &[
                    ("width", StyleValue::Number(200.0)),
                    ("height", StyleValue::Number(50.0)),
                    ("flexDirection", StyleValue::Str("row")),
                ],
            ),
            style_op(
                6,
                &[
                    ("marginLeft", StyleValue::Number(50.0)),
                    ("width", StyleValue::Number(20.0)),
                    ("height", StyleValue::Number(20.0)),
                ],
            ),
            style_op(
                8,
                &[
                    ("width", StyleValue::Number(20.0)),
                    ("height", StyleValue::Number(20.0)),
                ],
            ),
            Op::SetProp {
                id: 8,
                prop: Prop::PointerEvents(PointerEvents::None),
            },
            listen(4),
            listen(6),
            listen(8),
            insert(4, 6),
            insert(4, 8),
            insert(2, 4),
            insert(ROOT_ID, 2),
        ],
    );
    c.commit().unwrap();
    // On 6 (at 50..70 in 4, which is at 40 in the root).
    assert_eq!(
        c.press_target(2, point(px(55.0), px(45.0))),
        Some(PressTarget::Press(6, point(px(5.0), px(5.0))))
    );
    // On 8, which takes no pointer: 4 under it.
    assert_eq!(
        c.press_target(2, point(px(75.0), px(45.0))),
        Some(PressTarget::Press(4, point(px(75.0), px(5.0))))
    );
    // Past every view that hears presses.
    assert_eq!(c.press_target(2, point(px(10.0), px(120.0))), None);
    // The commit passes it on as the platforms report a press.
    c.components.presses.push((
        2,
        crate::PressEvent {
            page_position: point(px(55.0), px(45.0)),
            clicks: 2,
            ..Default::default()
        },
        crate::element::Answer::<bool>::new().1,
    ));
    c.commit();
    let pressed: Vec<_> = js_events(&mut c)
        .into_iter()
        .filter(|(_, kind, _)| *kind == EventKind::Press)
        .collect();
    assert!(matches!(
        &pressed[..],
        [(6, _, EventPayload::Press(p))] if p.position == point(px(5.0), px(5.0)) && p.clicks == 2
    ));
}

/// A component passes the pointer on into cell 6. Its button 8 starts
/// at (40, 20) in the scroll content, before the zoom and scroll offset.
fn zoomed_cell(zoom: f32) -> Core<FakeEngine> {
    let mut c = scroll_around_view(0.0, 60.0);
    views(
        &mut c,
        &[(8, 6, "ml-[20px] w-[20px] h-[20px] active:opacity-50")],
    );
    for event in [
        EventKind::Press,
        EventKind::MouseEnter,
        EventKind::MouseMove,
        EventKind::MouseLeave,
    ] {
        c.apply(Op::Listen {
            id: 8,
            event,
            enabled: true,
        })
        .unwrap();
    }
    c.commit();
    c.set_zoom(2, zoom);
    c.set_scroll_offset(2, point(px(0.0), px(4.0)), u32::MAX);
    c
}

#[test]
fn presses_passed_on_into_a_zoomed_cell_reach_its_button() {
    for zoom in [0.5, 1.0, 2.0] {
        let c = zoomed_cell(zoom);
        let at = point(px(45.0 * zoom), px(25.0 * zoom - 4.0));
        let button = Some(PressTarget::Press(8, point(px(5.0), px(5.0))));
        // The same press entering above or below the zoom crosses it once.
        assert_eq!(c.press_target(2, at), button);
        assert_eq!(c.press_target(6, at), button);
        assert_eq!(c.press_target(6, point(px(65.0 * zoom), at.y)), None);
    }
}

#[test]
fn a_pointer_down_passed_on_into_a_zoomed_cell_tracks_its_button() {
    let mut c = zoomed_cell(2.0);
    for (x, opacity) in [(90.0, 0.5), (130.0, 1.0)] {
        c.components
            .presses_down
            .push((6, Some(point(px(x), px(46.0)))));
        let style = c.commit().and_then(|batch| view_style_of(&batch, 8));
        assert_eq!(style.map(|s| s.opacity), Some(opacity));
    }
}

#[test]
fn hovers_passed_on_into_a_zoomed_cell_keep_page_and_local_points() {
    let mut c = zoomed_cell(2.0);
    let mut hover = |x| {
        let page = point(px(x), px(46.0));
        let mouse = crate::MouseEvent {
            page_position: page,
            ..Default::default()
        };
        c.components
            .hovers
            .push((6, Some(mouse), crate::element::Answer::new().1));
        c.commit();
        js_events(&mut c)
            .into_iter()
            .filter_map(|(id, kind, payload)| {
                let EventPayload::Mouse(m) = payload else {
                    return None;
                };
                assert_eq!(id, 8);
                assert_eq!(m.page_position, page);
                Some((kind, m.position))
            })
            .collect::<Vec<_>>()
    };
    let inside = point(px(5.0), px(5.0));
    assert_eq!(
        hover(90.0),
        [
            (EventKind::MouseEnter, inside),
            (EventKind::MouseMove, inside)
        ]
    );
    assert_eq!(
        hover(130.0),
        [(EventKind::MouseLeave, point(px(25.0), px(5.0)))]
    );
}

/// A press passed on onto an input (a table cell's editor, #6965) gives
/// it the focus and the caret at the press, as a pointer's press on it
/// would, rather than `onPress` to a pressable view around it.
#[test]
fn presses_passed_on_focus_an_input_at_the_press() {
    use crate::props::PointerEvents;
    let mut c = core();
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::View,
            },
            Op::Create {
                id: 4,
                tag: Tag::View,
            },
            Op::Create {
                id: 6,
                tag: Tag::Input,
            },
            style_op(
                2,
                &[
                    ("marginTop", StyleValue::Number(40.0)),
                    ("height", StyleValue::Number(100.0)),
                ],
            ),
            Op::SetProp {
                id: 2,
                prop: Prop::PointerEvents(PointerEvents::None),
            },
            style_op(
                4,
                &[
                    ("width", StyleValue::Number(200.0)),
                    ("height", StyleValue::Number(50.0)),
                    ("padding", StyleValue::Number(10.0)),
                ],
            ),
            style_op(
                6,
                &[
                    ("width", StyleValue::Number(100.0)),
                    ("height", StyleValue::Number(30.0)),
                ],
            ),
            Op::Listen {
                id: 4,
                event: EventKind::Press,
                enabled: true,
            },
            Op::Insert {
                parent: 4,
                child: 6,
                before: None,
            },
            Op::Insert {
                parent: 2,
                child: 4,
                before: None,
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    c.commit().unwrap();
    // On the input (at 10, 10 in 4, which is at 40 in the root).
    assert_eq!(
        c.press_target(2, point(px(30.0), px(55.0))),
        Some(PressTarget::Input(6, point(px(20.0), px(5.0))))
    );
    // Beside it: the pressable view around it.
    assert_eq!(
        c.press_target(2, point(px(150.0), px(55.0))),
        Some(PressTarget::Press(4, point(px(150.0), px(15.0))))
    );
    let (answer, slot) = crate::element::Answer::<bool>::new();
    c.components.presses.push((
        2,
        crate::PressEvent {
            page_position: point(px(30.0), px(55.0)),
            ..Default::default()
        },
        slot,
    ));
    let batch = c.commit().unwrap();
    let commands: Vec<_> = batch
        .items
        .iter()
        .filter_map(|i| match i {
            MountItem::Command { id, command } => Some((*id, command.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        commands,
        [
            (6, Command::FocusInPlace),
            (6, Command::SetSelectionAt(point(px(20.0), px(5.0)))),
        ]
    );
    assert!(
        js_events(&mut c)
            .iter()
            .all(|(_, kind, _)| *kind != EventKind::Press)
    );
    drop(answer);
}

#[test]
fn file_drop_callbacks_keep_urls_and_disabled_targets_unmount_their_events() {
    use crate::prelude::*;
    #[component]
    fn DropView() -> impl IntoElement {
        let received = signal(String::new());
        let disabled = signal(false);
        view()
            .disabled(move || disabled.get())
            .on_press(move |_: &()| disabled.set(true))
            .on_file_drag_enter(move |event: &crate::element::FileDragEvent| {
                received.set(format!("enter {}", event.uris.join("\n")))
            })
            .on_file_drag_over(move |event: &crate::MouseEvent| {
                received.set(format!(
                    "over {:?} {}",
                    event.position.x, event.modifiers.ctrl
                ))
            })
            .on_file_drag_leave(|_: &()| {})
            .on_file_drop(move |event: &crate::element::FileDropEvent| {
                received.set(format!(
                    "{} {}",
                    event.uris.join("\n"),
                    event.modifiers.ctrl
                ))
            })
            .child(text(move || received.get()))
    }
    let mut c = core();
    c.mount_root(&crate::element::Root::of::<DropView>());
    let batch = c.commit().unwrap();
    let host = batch
        .items
        .iter()
        .find_map(|item| match item {
            MountItem::Events { id, events } if events.contains(EventKind::FileDrop) => Some(*id),
            _ => None,
        })
        .unwrap();
    let uris = vec![
        "file:///tmp/a%20b.txt".into(),
        "file:///tmp/%E4%B8%AD%E6%96%87/".into(),
    ];
    assert!(c.component_event(
        host,
        EventKind::FileDragEnter,
        &EventPayload::FileDrop(uris.clone())
    ));
    let entered = c.commit().unwrap();
    assert!(entered.items.iter().any(|item| matches!(item,
        MountItem::Text { text, .. } if text.text == format!("enter {}", uris.join("\n")))));
    let at = crate::geometry::point(Points(4.0), Points(6.0));
    let ctrl = crate::keymap::Modifiers {
        ctrl: true,
        ..Default::default()
    };
    let over = crate::MouseEvent::new(at, at, ctrl, None);
    assert!(c.component_event(host, EventKind::FileDragOver, &EventPayload::Mouse(over)));
    let moved = c.commit().unwrap();
    assert!(moved.items.iter().any(|item| matches!(item,
        MountItem::Text { text, .. } if text.text == format!("over {:?} true", at.x))));
    assert!(c.component_event(
        host,
        EventKind::FileDrop,
        &EventPayload::FileDropAt {
            uris: uris.clone(),
            page_position: at,
            modifiers: ctrl,
        }
    ));
    let delivered = c.commit().unwrap();
    assert!(delivered.items.iter().any(|item| matches!(item,
        MountItem::Text { text, .. } if text.text == format!("{} true", uris.join("\n")))));
    assert!(c.component_event(host, EventKind::Press, &EventPayload::None));
    let disabled = c.commit().unwrap();
    let events = disabled
        .items
        .iter()
        .find_map(|item| match item {
            MountItem::Events { id, events } if *id == host => Some(*events),
            _ => None,
        })
        .unwrap();
    for event in [
        EventKind::FileDragEnter,
        EventKind::FileDragOver,
        EventKind::FileDragLeave,
        EventKind::FileDrop,
    ] {
        assert!(!events.contains(event));
    }
}

#[test]
fn a_file_drop_effect_follows_what_the_source_allows() {
    use crate::prelude::*;
    #[component]
    fn DropView() -> impl IntoElement {
        let moves = signal(false);
        view()
            .file_drop_effect(move || match moves.get() {
                true => FileDropEffect::Move,
                false => FileDropEffect::Copy,
            })
            .on_file_drag_enter(move |e: &FileDragEvent| {
                moves.set(e.allowed_effects.contains(&FileDropEffect::Move));
            })
            .on_file_drop(|_: &FileDropEvent| {})
    }
    let mut c = core();
    c.mount_root(&crate::element::Root::of::<DropView>());
    let chosen = |batch: crate::MountBatch| {
        batch.items.into_iter().find_map(|item| match item {
            MountItem::ViewProps { id, props } => props.file_drop_effect.map(|e| (id, e)),
            _ => None,
        })
    };
    let (id, effect) = chosen(c.commit().unwrap()).expect("the choice is mounted");
    assert_eq!(effect, FileDropEffect::Copy);
    let uris = vec!["file:///tmp/a.txt".to_owned()];
    let offered = |allowed: &[FileDropEffect]| {
        let mut contents =
            crate::FileContents::new(Vec::new(), Vec::new(), None).with_uris(uris.clone());
        contents.allowed_effects = allowed.to_vec();
        EventPayload::FileContents(Box::new(contents))
    };
    let both = offered(&[FileDropEffect::Copy, FileDropEffect::Move]);
    c.component_event(id, EventKind::FileDragEnter, &both);
    assert_eq!(
        chosen(c.commit().unwrap()),
        Some((id, FileDropEffect::Move))
    );
    // A platform that says nothing of it allows a copy.
    for copies in [offered(&[]), EventPayload::FileDrop(uris.clone())] {
        c.component_event(id, EventKind::FileDragEnter, &both);
        c.commit();
        c.component_event(id, EventKind::FileDragEnter, &copies);
        assert_eq!(
            chosen(c.commit().unwrap()),
            Some((id, FileDropEffect::Copy))
        );
    }
}

#[test]
fn mouse_ups_reach_rust_listeners_with_their_positions_and_button() {
    use crate::prelude::*;
    #[component]
    fn Release() -> impl IntoElement {
        let at = signal(String::new());
        view()
            .on_mouse_up(move |e: &MouseEvent| {
                at.set(format!(
                    "{} {} {} {} {:?}",
                    e.position.x.0,
                    e.position.y.0,
                    e.page_position.x.0,
                    e.page_position.y.0,
                    e.button.unwrap()
                ))
            })
            .child(text(move || at.get()))
    }
    let mut c = core();
    c.mount_root(&crate::element::Root::of::<Release>());
    let batch = c.commit().unwrap();
    let host = batch
        .items
        .iter()
        .find_map(|item| match item {
            MountItem::Events { id, events } if events.contains(EventKind::MouseUp) => Some(*id),
            _ => None,
        })
        .expect("the listening view mounts MouseUp in its event mask");
    let event = crate::MouseEvent::released(
        point(px(6.0), px(7.0)),
        point(px(16.0), px(27.0)),
        crate::keymap::Modifiers::default(),
        crate::MouseButton::Right,
    );
    assert!(c.component_event(host, EventKind::MouseUp, &EventPayload::Mouse(event)));
    let delivered = c.commit().unwrap();
    assert!(delivered.items.iter().any(|item| matches!(item,
        MountItem::Text { text, .. } if text.text == "6 7 16 27 Right")));
}

#[test]
fn mouse_downs_reach_rust_listeners_with_the_button_held() {
    use crate::prelude::*;
    #[component]
    fn Press() -> impl IntoElement {
        let at = signal(String::new());
        view()
            .on_mouse_down(move |e: &MouseEvent| {
                let (x, y) = (e.position.x.0, e.position.y.0);
                at.set(format!("{x} {y} {:?} {:?}", e.button, e.pressed_button));
            })
            .child(text(move || at.get()))
    }
    let mut c = core();
    c.mount_root(&crate::element::Root::of::<Press>());
    let batch = c.commit().unwrap();
    let down = |item: &MountItem| match item {
        MountItem::Events { id, events } if events.contains(EventKind::MouseDown) => Some(*id),
        _ => None,
    };
    let host = batch.items.iter().find_map(down).unwrap();
    let event = crate::MouseEvent::pressed(
        point(px(6.0), px(7.0)),
        point(px(16.0), px(27.0)),
        crate::keymap::Modifiers::default(),
        crate::MouseButton::Middle,
    );
    assert_eq!(event.pressure, 0.5);
    assert!(c.component_event(host, EventKind::MouseDown, &EventPayload::Mouse(event)));
    let delivered = c.commit().unwrap();
    assert!(delivered.items.iter().any(|item| matches!(item,
        MountItem::Text { text, .. } if text.text == "6 7 Some(Middle) Some(Middle)")));
}

#[test]
fn pinches_reach_rust_listeners_with_their_delta_and_phase() {
    use crate::prelude::*;
    #[component]
    fn Canvas() -> impl IntoElement {
        let at = signal(String::new());
        view()
            .on_pinch(move |e: &PinchEvent| {
                at.set(format!(
                    "{} {} {} {}",
                    e.position.x.0,
                    e.page_position.y.0,
                    e.delta.0,
                    e.phase.name()
                ))
            })
            .child(text(move || at.get()))
    }
    let mut c = core();
    c.mount_root(&crate::element::Root::of::<Canvas>());
    let batch = c.commit().unwrap();
    let host = batch
        .items
        .iter()
        .find_map(|item| match item {
            MountItem::Events { id, events } if events.contains(EventKind::Pinch) => Some(*id),
            _ => None,
        })
        .expect("the listening view mounts Pinch in its event mask");
    let event = crate::PinchEvent::new(
        point(px(4.0), px(5.0)),
        point(px(14.0), px(25.0)),
        crate::geometry::Percentage(0.5),
        crate::PinchPhase::Move,
        Default::default(),
    );
    assert!(c.component_event(host, EventKind::Pinch, &EventPayload::Pinch(event)));
    let delivered = c.commit().unwrap();
    assert!(delivered.items.iter().any(|item| matches!(item,
        MountItem::Text { text, .. } if text.text == "4 25 0.5 move")));
}

#[test]
fn wheels_reach_rust_listeners_with_their_delta() {
    use crate::prelude::*;
    #[component]
    fn Canvas() -> impl IntoElement {
        let at = signal(String::new());
        view()
            .on_wheel(move |e: &WheelEvent| {
                let (dx, dy) = e.delta.xy();
                at.set(format!(
                    "{} {} {dx} {dy} {} {}",
                    e.position.x.0,
                    e.page_position.y.0,
                    e.delta.precise(),
                    e.modifiers.ctrl
                ))
            })
            .child(text(move || at.get()))
    }
    let mut c = core();
    c.mount_root(&crate::element::Root::of::<Canvas>());
    let batch = c.commit().unwrap();
    let host = batch
        .items
        .iter()
        .find_map(|item| match item {
            MountItem::Events { id, events } if events.contains(EventKind::Wheel) => Some(*id),
            _ => None,
        })
        .expect("the listening view mounts Wheel in its event mask");
    let event = crate::WheelEvent::new(
        point(px(4.0), px(5.0)),
        point(px(14.0), px(25.0)),
        crate::WheelDelta::Lines(point(0.0, -2.0)),
        crate::keymap::Modifiers {
            ctrl: true,
            ..Default::default()
        },
    );
    assert!(c.component_event(host, EventKind::Wheel, &EventPayload::Wheel(event)));
    let delivered = c.commit().unwrap();
    assert!(delivered.items.iter().any(|item| matches!(item,
        MountItem::Text { text, .. } if text.text == "4 25 0 -2 false true")));
}

#[test]
fn hint_open_changes_sync_the_overlay_once() {
    use StyleValue::Number;
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 4,
                tag: Tag::Overlay,
            },
            overlay_prop(
                4,
                crate::OverlayProp::Hint(Some(std::time::Duration::from_millis(300))),
            ),
            Op::Insert {
                parent: 2,
                child: 4,
                before: None,
            },
        ],
    );
    c.commit();
    assert_eq!(c.overlay_state.shown, 0);

    apply(
        &mut c,
        vec![overlay_prop(4, crate::OverlayProp::Open(Some(true)))],
    );
    let batch = c.commit().unwrap();
    assert!(inserts(&batch).contains(&(ROOT_ID, 4, None)));
    assert_eq!(c.overlay_state.shown, 1);

    // A commit changing nothing does not take the shown hint out and put it
    // back, nor work out its host again.
    assert!(!c.overlay_state.hosts_dirty);
    assert!(!c.overlay_state.listeners_dirty);
    assert!(c.commit().is_none(), "no overlay work and no mount batch");

    apply(
        &mut c,
        vec![overlay_prop(4, crate::OverlayProp::Open(Some(false)))],
    );
    let batch = c.commit().unwrap();
    assert!(
        batch
            .items
            .iter()
            .any(|i| matches!(i, MountItem::Remove { id: 4 }))
    );
    assert_eq!(c.overlay_state.shown, 0);
}

#[test]
fn a_late_created_explicit_hint_anchor_starts_listening() {
    let mut c = toolbar_core(&[]);
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 4,
                tag: Tag::Overlay,
            },
            overlay_prop(
                4,
                crate::OverlayProp::Hint(Some(std::time::Duration::from_millis(300))),
            ),
            overlay_prop(
                4,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(20)),
            ),
            Op::Insert {
                parent: ROOT_ID,
                child: 4,
                before: None,
            },
        ],
    );
    c.commit();
    assert!(hint_watched(&c, &[20]).is_empty());

    add(
        &mut c,
        20,
        Tag::View,
        ROOT_ID,
        &[("height", StyleValue::Number(40.0))],
    );
    c.commit();
    assert_eq!(hint_watched(&c, &[20]), [20]);
}

#[test]
fn creating_an_explicit_hint_anchor_marks_overlay_listeners_dirty() {
    let mut c = toolbar_core(&[]);
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 4,
                tag: Tag::Overlay,
            },
            overlay_prop(
                4,
                crate::OverlayProp::Hint(Some(std::time::Duration::from_millis(300))),
            ),
            overlay_prop(
                4,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(20)),
            ),
            Op::Insert {
                parent: ROOT_ID,
                child: 4,
                before: None,
            },
        ],
    );
    c.commit();
    assert!(!c.overlay_state.listeners_dirty);

    apply(
        &mut c,
        vec![Op::Create {
            id: 20,
            tag: Tag::View,
        }],
    );
    assert!(c.overlay_state.listeners_dirty);
    assert!(!c.overlay_state.hosts_dirty);

    apply(
        &mut c,
        vec![Op::Insert {
            parent: ROOT_ID,
            child: 20,
            before: None,
        }],
    );
    c.commit();
    assert_eq!(hint_watched(&c, &[20]), [20]);
}

#[test]
fn a_back_gesture_an_overlay_takes_stays_the_overlays() {
    use crate::{BackPhase, BackProgressEvent, PanEdge, geometry::Percentage};
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[]);
    add(&mut c, 4, Tag::Overlay, 2, &[]);
    apply(
        &mut c,
        vec![
            overlay_prop(
                4,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(2)),
            ),
            Op::Listen {
                id: 4,
                event: EventKind::Cancel,
                enabled: true,
            },
            Op::Listen {
                id: ROOT_ID,
                event: EventKind::BackProgress,
                enabled: true,
            },
        ],
    );
    c.commit();
    let step =
        |phase| BackProgressEvent::new(phase, Percentage(0.5), Some(PanEdge::Left)).payload();
    // The overlay takes the press: JS's listeners hear none of the steps,
    // even once the overlay stops listening during the gesture.
    assert!(c.component_event(ROOT_ID, EventKind::BackProgress, &step(BackPhase::Start)));
    apply(
        &mut c,
        vec![Op::Listen {
            id: 4,
            event: EventKind::Cancel,
            enabled: false,
        }],
    );
    c.commit();
    assert!(c.component_event(ROOT_ID, EventKind::BackProgress, &step(BackPhase::Move)));
    assert!(c.component_event(ROOT_ID, EventKind::BackProgress, &step(BackPhase::Cancel)));
    // Without it, the next gesture is the app's.
    assert!(!c.component_event(ROOT_ID, EventKind::BackProgress, &step(BackPhase::Start)));
    assert!(!c.component_event(ROOT_ID, EventKind::BackProgress, &step(BackPhase::Move)));
}

#[test]
fn a_secondary_click_is_a_press_outside_the_overlays_it_misses() {
    use StyleValue::Number;
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    add(&mut c, 4, Tag::Overlay, 2, &[]);
    add(&mut c, 6, Tag::Overlay, 4, &[]);
    add(&mut c, 8, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    add(&mut c, 10, Tag::View, 8, &[]);
    add(&mut c, 12, Tag::View, 6, &[]);
    add(&mut c, 14, Tag::View, 2, &[]);
    apply(
        &mut c,
        vec![
            overlay_prop(
                4,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(2)),
            ),
            Op::Listen {
                id: 4,
                event: EventKind::PressOutside,
                enabled: true,
            },
        ],
    );
    c.commit().unwrap();
    js_events(&mut c);

    let menu = |pointer_type| {
        crate::ContextMenuEvent::new(
            point(px(1.0), px(2.0)),
            point(px(5.0), px(46.0)),
            Default::default(),
            pointer_type,
        )
    };
    let mouse = Some(crate::PointerType::Mouse);
    for (id, pointer_type, outside) in [
        // Another view, and a view inside it.
        (8, mouse, true),
        (10, mouse, true),
        // The anchor and what is in it, the overlay, one inside it.
        (2, mouse, false),
        (14, mouse, false),
        (4, mouse, false),
        (12, mouse, false),
        // The keyboard and a long press do not press.
        (10, None, false),
        (10, Some(crate::PointerType::Touch), false),
    ] {
        let events = c.context_menu_presses_outside(id, &menu(pointer_type));
        let pressed = events
            .iter()
            .find_map(|(at, payload)| (*at == 4).then_some(payload));
        assert_eq!(pressed.is_some(), outside, "{id} {pointer_type:?}");
        if let Some(payload) = pressed {
            assert_eq!(
                payload,
                &EventPayload::Map(vec![(
                    "pagePosition",
                    PayloadValue::Point(point(px(5.0), px(46.0)))
                )])
            );
        }
    }
}

#[test]
fn tooltips_show_after_the_pointer_rests_and_hide_when_it_leaves_or_presses() {
    use StyleValue::Number;
    let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let mut c = core();
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::Linux,
        idiom: crate::platform::Idiom::Desktop,
        ..crate::element::Environment::default()
    });
    add(
        &mut c,
        2,
        Tag::View,
        ROOT_ID,
        &[
            ("marginTop", Number(100.0)),
            ("width", Number(80.0)),
            ("height", Number(40.0)),
        ],
    );
    apply(
        &mut c,
        vec![
            // The app's element, out of the tree.
            Op::Create {
                id: 4,
                tag: Tag::Text,
            },
            Op::CreateText {
                id: 6,
                text: "Saves it".into(),
            },
            Op::Insert {
                parent: 4,
                child: 6,
                before: None,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::Tooltip(crate::overlay::TooltipContent::Node(4)),
            },
        ],
    );
    let batch = c.commit().unwrap();
    // The element follows the pointer; the tooltip waits out of the view.
    assert_eq!(
        mounts_listening(&batch, 2, EventKind::MouseEnter),
        Some(true)
    );
    assert!(texts_of(&batch).is_empty(), "{:?}", texts_of(&batch));

    c.component_event(
        2,
        EventKind::MouseEnter,
        &EventPayload::Mouse(crate::MouseEvent::default()),
    );
    c.run_component_tasks();
    assert!(c.commit().is_none());
    clock.advance_to(crate::time::now() + std::time::Duration::from_millis(499));
    c.run_component_tasks();
    assert!(c.commit().is_none());
    clock.advance_to(crate::time::now() + std::time::Duration::from_millis(1));
    c.run_component_tasks();
    let batch = c.commit().unwrap();
    assert_eq!(texts_of(&batch), ["Saves it"]);
    // In the root view, above the element.
    let overlay = inserts(&batch)
        .into_iter()
        .find(|&(p, ..)| p == ROOT_ID)
        .map(|(_, child, _)| child)
        .expect("the tooltip's overlay in the root view");
    let frame = frame_of(&batch, overlay).unwrap();
    assert_eq!(frame.bottom(), px(96.0));

    // Leaving hides it.
    c.component_event(
        2,
        EventKind::MouseLeave,
        &EventPayload::Mouse(crate::MouseEvent::default()),
    );
    let batch = c.commit().unwrap();
    assert!(
        batch
            .items
            .iter()
            .any(|i| matches!(i, MountItem::Remove { id } if *id == overlay))
    );

    // A press hides it too, until the pointer comes again.
    c.component_event(
        2,
        EventKind::MouseEnter,
        &EventPayload::Mouse(crate::MouseEvent::default()),
    );
    clock.advance_to(crate::time::now() + std::time::Duration::from_millis(500));
    c.run_component_tasks();
    assert!(c.commit().is_some());
    c.component_event(ROOT_ID, EventKind::Touch, &touch_down(vec![2, ROOT_ID]));
    let batch = c.commit().unwrap();
    assert!(
        batch
            .items
            .iter()
            .any(|i| matches!(i, MountItem::Remove { id } if *id == overlay))
    );
    clock.advance_to(crate::time::now() + std::time::Duration::from_millis(1000));
    c.run_component_tasks();
    assert!(c.commit().is_none());

    // No tooltip: the element no longer follows the pointer.
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 2,
            prop: Prop::Tooltip(crate::overlay::TooltipContent::None),
        }],
    );
    let batch = c.commit().unwrap();
    assert_eq!(
        mounts_listening(&batch, 2, EventKind::MouseEnter),
        Some(false)
    );
}

#[test]
fn tooltips_wait_for_nothing_on_touch_screens() {
    use StyleValue::Number;
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    apply(
        &mut c,
        vec![
            // The app's element, out of the tree.
            Op::Create {
                id: 4,
                tag: Tag::Text,
            },
            Op::CreateText {
                id: 6,
                text: "Saves it".into(),
            },
            Op::Insert {
                parent: 4,
                child: 6,
                before: None,
            },
            Op::SetProp {
                id: 2,
                prop: Prop::Tooltip(crate::overlay::TooltipContent::Node(4)),
            },
        ],
    );
    let batch = c.commit().unwrap();
    assert_eq!(mounts_listening(&batch, 2, EventKind::MouseEnter), None);
}

#[test]
fn a_hint_overlay_inside_an_element_names_it_as_its_tooltip() {
    use StyleValue::Number;
    let mut c = core();
    // As Rust's `.tooltip(..)` makes it: the hint overlay is the element's
    // own child, with no `tooltip` prop.
    add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    add(&mut c, 4, Tag::Image, 2, &[("width", Number(16.0))]);
    c.commit();
    let mut ops = vec![
        Op::Create {
            id: 6,
            tag: Tag::Overlay,
        },
        overlay_prop(
            6,
            crate::OverlayProp::Hint(Some(std::time::Duration::from_millis(300))),
        ),
        Op::Create {
            id: 8,
            tag: Tag::Text,
        },
        Op::CreateText {
            id: 10,
            text: "Save".into(),
        },
        Op::Insert {
            parent: 8,
            child: 10,
            before: None,
        },
        Op::Insert {
            parent: 6,
            child: 8,
            before: None,
        },
    ];
    ops.push(Op::Insert {
        parent: 2,
        child: 6,
        before: None,
    });
    apply(&mut c, ops);
    let batch = c.commit().unwrap();
    assert_eq!(named_in(&batch, 2), Some(Some("Save".into())));
    // Its own label wins.
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 2,
            prop: Prop::Accessibility(AccessibilityProp::Label(Some("Save file".into()))),
        }],
    );
    let batch = c.commit().unwrap();
    assert_eq!(named_in(&batch, 2), Some(Some("Save file".into())));
    // The hint gone, the label is its own still.
    apply(
        &mut c,
        vec![Op::Remove {
            parent: 2,
            child: 6,
        }],
    );
    c.commit();
    let key = c.key(2).unwrap();
    assert_eq!(
        c.nodes[key as usize]
            .props
            .as_ref()
            .and_then(|p| p.accessibility.label.as_deref()),
        Some("Save file")
    );
}

#[test]
fn a_click_that_focuses_the_trigger_leaves_its_tooltip_to_the_pointer() {
    use StyleValue::Number;

    use crate::{platform::InputModality, tailwind::state::FOCUSED};
    let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let mut c = core();
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::Linux,
        idiom: crate::platform::Idiom::Desktop,
        ..crate::element::Environment::default()
    });
    add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    give_tooltip(&mut c, 2, 4, "Saves it");
    c.commit();
    let mouse = EventPayload::Mouse(crate::MouseEvent::default());
    let rest = |c: &mut Core<FakeEngine>| {
        clock.advance_to(crate::time::now() + std::time::Duration::from_millis(500));
        c.run_component_tasks();
        c.commit();
    };
    // The pointer rests on the trigger: its tooltip shows.
    c.component_event(2, EventKind::MouseEnter, &mouse);
    rest(&mut c);
    assert!(tooltip_shown(&c, 2));
    // A click: the button goes down on the trigger, which hides the hint,
    // and gives it the focus, as AppKit gives a clicked stop the focus.
    c.set_input_modality(InputModality::Pointer);
    c.component_event(ROOT_ID, EventKind::Touch, &touch_down(vec![2, ROOT_ID]));
    c.set_states(2, FOCUSED);
    c.commit();
    assert!(
        !tooltip_shown(&c, 2),
        "the click hid it, and the focus it gave shows none"
    );
    // The pointer leaves, the focus staying: nothing is left up.
    c.component_event(2, EventKind::MouseLeave, &mouse);
    rest(&mut c);
    assert!(!tooltip_shown(&c, 2), "nothing stays once the pointer left");
    // The pointer coming again shows it after its delay, and leaving
    // hides it, the focus still on the trigger.
    c.component_event(2, EventKind::MouseEnter, &mouse);
    rest(&mut c);
    assert!(tooltip_shown(&c, 2));
    c.component_event(2, EventKind::MouseLeave, &mouse);
    c.commit();
    assert!(!tooltip_shown(&c, 2));
}

#[test]
fn a_tooltip_the_content_brings_under_the_pointer_waits_for_it_to_move() {
    use StyleValue::Number;
    let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let mut c = core();
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::Linux,
        idiom: crate::platform::Idiom::Desktop,
        ..crate::element::Environment::default()
    });
    add(&mut c, 2, Tag::View, ROOT_ID, &[("height", Number(40.0))]);
    // Asked for with the listeners themselves, not once it comes under the pointer.
    let asks = |c: &mut Core<FakeEngine>| {
        let items = c.commit().map(|batch| batch.items).unwrap_or_default();
        items
            .iter()
            .any(|item| matches!(item, MountItem::Events { id: 2, events } if events.first_move()))
    };
    assert!(!asks(&mut c));
    give_tooltip(&mut c, 2, 4, "Saves it");
    assert!(asks(&mut c));
    let still = EventPayload::Mouse(crate::MouseEvent {
        at_rest: true,
        ..Default::default()
    });
    let moved = EventPayload::Mouse(crate::MouseEvent::default());
    let press = touch_down(vec![2, ROOT_ID]);
    use EventKind::{MouseEnter, MouseLeave, MouseMove, PressDown, Touch};
    // Whether the tooltip shows `wait` ms after the event.
    let shows = |c: &mut Core<FakeEngine>, kind, event, wait| {
        // The platforms tell touches on the root.
        c.component_event(if kind == Touch { ROOT_ID } else { 2 }, kind, event);
        clock.advance_to(crate::time::now() + std::time::Duration::from_millis(wait));
        c.run_component_tasks();
        c.commit();
        tooltip_shown(c, 2)
    };
    // A scroll that takes the trigger through under the pointer mounts nothing.
    for (kind, event) in [(MouseEnter, &still), (MouseLeave, &still)] {
        c.component_event(2, kind, event);
        assert!(c.commit().is_none());
    }
    // A modifier key is told as a move where the pointer rests, and it may
    // press something elsewhere.
    for (kind, event, wait, shown) in [
        (MouseEnter, &still, 500, false),
        (MouseMove, &still, 500, false),
        (PressDown, &EventPayload::None, 500, false),
        (MouseMove, &moved, 400, false),
        // Put back in the page under the pointer: no leave comes first.
        (MouseEnter, &still, 100, true),
        (MouseEnter, &still, 500, true),
        (MouseLeave, &moved, 1000, false),
        (MouseEnter, &moved, 100, false),
        (MouseEnter, &still, 100, false),
        (MouseLeave, &moved, 1000, false),
        // Gone before the pointer moved, or pressed: nothing waits for it.
        (MouseEnter, &still, 500, false),
        (MouseLeave, &still, 500, false),
        (MouseMove, &moved, 500, false),
        (MouseEnter, &still, 500, false),
        (Touch, &press, 500, false),
        (MouseMove, &moved, 500, false),
    ] {
        assert_eq!(
            shows(&mut c, kind, event, wait),
            shown,
            "{kind:?} {event:?}"
        );
    }
}

#[test]
fn a_click_into_a_field_shows_its_focus_but_leaves_its_tooltip_to_the_pointer() {
    use crate::{platform::InputModality, tailwind::state::FOCUSED};
    let mut c = core();
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 2,
                tag: Tag::Input,
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
        ],
    );
    give_tooltip(&mut c, 2, 4, "Your name");
    c.commit();
    c.set_input_modality(InputModality::Pointer);
    c.set_states(2, FOCUSED);
    c.commit();
    // `focus-visible:` shows on a field that edits whatever gave it the
    // focus; its hint does not.
    assert!(focus_visible(&c, 2));
    assert!(!tooltip_shown(&c, 2));
}

/// An element listens to the pointer while its tooltip's hint is in the
/// view, whatever starts and stops listening beside it in the same commit.
#[test]
fn hint_anchors_listen_while_their_hints_are_in_the_view() {
    let ids: Vec<NodeId> = (0..8).map(|i| 2 + i * 8).collect();
    let mut c = toolbar_core(&ids);
    for &id in &ids[..6] {
        give_tooltip(&mut c, id, id + 2, "Tool");
    }
    c.commit();
    assert_eq!(hint_watched(&c, &ids), ids[..6]);
    // One hides, one loses its tooltip, one past them gains one.
    apply(
        &mut c,
        vec![
            style_op(ids[1], &[("display", StyleValue::Str("none"))]),
            Op::SetProp {
                id: ids[3],
                prop: Prop::Tooltip(crate::overlay::TooltipContent::None),
            },
        ],
    );
    give_tooltip(&mut c, ids[6], ids[6] + 2, "Tool");
    c.commit();
    assert_eq!(
        hint_watched(&c, &ids),
        [ids[0], ids[2], ids[4], ids[5], ids[6]]
    );
    // The hidden one shows again; one goes, and a view made in the same
    // commit (which may take its key) listens for its own tooltip.
    apply(
        &mut c,
        vec![
            style_op(ids[1], &[("display", StyleValue::Str("flex"))]),
            Op::Remove {
                parent: ROOT_ID,
                child: ids[4],
            },
            Op::Release { id: ids[4] },
        ],
    );
    add(
        &mut c,
        200,
        Tag::View,
        ROOT_ID,
        &[("height", StyleValue::Number(40.0))],
    );
    give_tooltip(&mut c, 200, 202, "Tool");
    c.commit();
    let mut all = ids.clone();
    all.push(200);
    assert_eq!(
        hint_watched(&c, &all),
        [ids[0], ids[1], ids[2], ids[5], ids[6], 200]
    );
}

/// A hint anchored explicitly to a span listens through the text block the
/// span is in now, after the span moves to another block.
#[test]
fn moving_a_hint_watched_span_rewatches_its_new_text_block() {
    let mut c = core();
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::MacOs,
        idiom: crate::platform::Idiom::Desktop,
        ..crate::element::Environment::default()
    });
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 10,
                tag: Tag::Text,
            },
            Op::Create {
                id: 12,
                tag: Tag::Text,
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 10,
                before: None,
            },
            Op::Insert {
                parent: ROOT_ID,
                child: 12,
                before: None,
            },
            Op::Create {
                id: 14,
                tag: Tag::Text,
            },
            Op::Insert {
                parent: 10,
                child: 14,
                before: None,
            },
            Op::Create {
                id: 20,
                tag: Tag::Overlay,
            },
            overlay_prop(
                20,
                crate::OverlayProp::Hint(Some(std::time::Duration::from_millis(300))),
            ),
            overlay_prop(
                20,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(14)),
            ),
            Op::Insert {
                parent: ROOT_ID,
                child: 20,
                before: None,
            },
        ],
    );
    c.commit();
    assert_eq!(hint_watched(&c, &[10, 12, 14]), [10, 14]);

    apply(
        &mut c,
        vec![
            Op::Remove {
                parent: 10,
                child: 14,
            },
            Op::Insert {
                parent: 12,
                child: 14,
                before: None,
            },
        ],
    );
    c.commit();
    assert_eq!(hint_watched(&c, &[10, 12, 14]), [12, 14]);
}

/// Each of a document's links has a hint whose anchor listens while it is
/// in the view, and every commit tells which anchors start and stop: it
/// walks them once, so four times the links is about four times the work.
#[test]
fn hint_anchors_are_looked_at_once_a_commit() {
    let (few, many) = (hint_watch_work(400), hint_watch_work(1_600));
    assert!(
        many <= 5 * few.max(1),
        "{few} for 400 links, {many} for 1,600"
    );
}

/// A commit that changes nothing, with `n` tooltips' hints in the view
/// twelve views deep, as a document's links are: on a desktop, where
/// their anchors listen to the pointer, and on a phone, where they do not.
/// `cargo test --release -p nsh-core --lib bench_hint_overlays_per_commit
/// -- --ignored --nocapture`
#[test]
#[ignore]
fn bench_hint_overlays_per_commit() {
    use crate::platform::{Idiom, Os};
    for (os, idiom) in [(Os::MacOs, Idiom::Desktop), (Os::Ios, Idiom::Phone)] {
        for n in [250u32, 1_000, 2_000, 4_000] {
            let mut c = core();
            c.set_environment(crate::element::Environment {
                os,
                idiom,
                ..crate::element::Environment::default()
            });
            let mut parent = ROOT_ID;
            for depth in 0..12 {
                let id = 1_000_000 + depth * 2;
                add(&mut c, id, Tag::View, parent, &[]);
                parent = id;
            }
            for i in 0..n {
                let id = 2 + i * 8;
                add(
                    &mut c,
                    id,
                    Tag::View,
                    parent,
                    &[("height", StyleValue::Number(20.0))],
                );
                give_tooltip(&mut c, id, id + 2, "Link");
            }
            c.commit();
            c.commit();
            let runs = 200;
            let best = (0..5)
                .map(|_| {
                    let start = std::time::Instant::now();
                    for _ in 0..runs {
                        c.commit();
                    }
                    start.elapsed() / runs
                })
                .min()
                .unwrap();
            eprintln!(
                "{idiom:?} {n} tooltips ({} anchors listening): {best:?} a commit",
                c.overlay_state.hinting.len(),
            );
        }
    }
}

#[test]
fn a_press_ends_the_tooltips_grace_period_and_the_focus_starts_none() {
    use crate::{platform::InputModality, tailwind::state::FOCUSED};
    let clock = crate::time::Clock::manual(std::time::SystemTime::UNIX_EPOCH);
    let _clock = clock.enter();
    let mut c = toolbar_core(&[2, 8, 26]);
    // Windows: its tooltips follow the keyboard's focus too.
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::Windows,
        idiom: crate::platform::Idiom::Desktop,
        ..crate::element::Environment::default()
    });
    give_tooltip(&mut c, 2, 4, "Move");
    give_tooltip(&mut c, 8, 10, "Pen");
    c.commit();
    let mouse = EventPayload::Mouse(crate::MouseEvent::default());
    let wait = |c: &mut Core<FakeEngine>, ms: u64| {
        clock.advance_to(crate::time::now() + std::time::Duration::from_millis(ms));
        c.run_component_tasks();
        c.commit();
    };
    // Shown on the first tool, then at once on the second.
    c.component_event(2, EventKind::MouseEnter, &mouse);
    wait(&mut c, 500);
    c.component_event(2, EventKind::MouseLeave, &mouse);
    c.component_event(8, EventKind::MouseEnter, &mouse);
    c.commit();
    assert!(tooltip_shown(&c, 8));
    // A press on the second hides its tooltip and ends the grace period:
    // back on the first, it waits its delay.
    c.component_event(ROOT_ID, EventKind::Touch, &touch_down(vec![8, ROOT_ID]));
    c.commit();
    assert!(!tooltip_shown(&c, 8));
    c.component_event(8, EventKind::MouseLeave, &mouse);
    c.component_event(2, EventKind::MouseEnter, &mouse);
    c.commit();
    assert!(!tooltip_shown(&c, 2), "a press ends the grace period");
    wait(&mut c, 500);
    assert!(tooltip_shown(&c, 2));
    c.component_event(2, EventKind::MouseLeave, &mouse);
    wait(&mut c, 300);
    // The keyboard's focus shows the first at once; the pointer coming to
    // the second waits its delay, and the focus leaving starts nothing.
    c.set_input_modality(InputModality::Keyboard);
    c.set_states(2, FOCUSED);
    c.commit();
    assert!(
        tooltip_shown(&c, 2),
        "the keyboard's focus shows it at once"
    );
    c.component_event(8, EventKind::MouseEnter, &mouse);
    c.commit();
    assert!(!tooltip_shown(&c, 8), "a hint the focus shows starts none");
    c.component_event(8, EventKind::MouseLeave, &mouse);
    // Tab to a view with no tooltip.
    c.set_states(26, FOCUSED);
    c.set_states(2, 0);
    c.commit();
    assert!(!tooltip_shown(&c, 2));
    c.component_event(8, EventKind::MouseEnter, &mouse);
    c.commit();
    assert!(!tooltip_shown(&c, 8), "nor does the focus leaving");
    wait(&mut c, 500);
    assert!(tooltip_shown(&c, 8));
}

#[test]
fn js_turning_its_back_listener_off_leaves_back_to_a_shown_overlay() {
    // JS listens to back and stops while a popover hearing back shows: the
    // root keeps listening, and back still closes the popover.
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[]);
    add(&mut c, 4, Tag::Overlay, 2, &[]);
    let js_back = |enabled| Op::Listen {
        id: ROOT_ID,
        event: EventKind::BackPress,
        enabled,
    };
    apply(
        &mut c,
        vec![
            overlay_prop(
                4,
                crate::OverlayProp::Anchor(crate::overlay::OverlayAnchor::Node(2)),
            ),
            Op::Listen {
                id: 4,
                event: EventKind::Cancel,
                enabled: true,
            },
        ],
    );
    c.commit();
    let root_hears_back = |c: &Core<FakeEngine>| {
        let root = c.key(ROOT_ID).unwrap();
        c.nodes[root as usize]
            .mounted_events()
            .contains(EventKind::BackPress)
    };
    assert!(root_hears_back(&c), "the popover hears back");

    apply(&mut c, vec![js_back(true)]);
    c.commit();
    apply(&mut c, vec![js_back(false)]);
    c.commit();
    assert!(root_hears_back(&c), "the popover still hears back");
    js_events(&mut c);
    assert!(c.component_event(ROOT_ID, EventKind::BackPress, &EventPayload::None));
    let events = js_events(&mut c);
    assert!(
        events.contains(&(4, EventKind::Cancel, EventPayload::None)),
        "{events:?}"
    );
}

/// Unrelated DOM inserts/removes do not dirty or rescan dormant hint overlays,
/// and bulk teardown cleans every overlay structure cleanly.
#[test]
fn unrelated_mutations_skip_dormant_hint_overlays_and_unmount_cleans_all() {
    let mut c = core();
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::MacOs,
        idiom: crate::platform::Idiom::Desktop,
        ..crate::element::Environment::default()
    });
    add(&mut c, 2, Tag::View, ROOT_ID, &[]);
    add(&mut c, 4, Tag::View, ROOT_ID, &[]);
    let n = 200u32;
    for i in 0..n {
        let anchor = 10 + i * 2;
        let overlay = anchor + 1;
        add(
            &mut c,
            anchor,
            Tag::View,
            2,
            &[("height", StyleValue::Number(16.0))],
        );
        apply(
            &mut c,
            vec![
                Op::Create {
                    id: overlay,
                    tag: Tag::Overlay,
                },
                overlay_prop(
                    overlay,
                    crate::OverlayProp::Hint(Some(std::time::Duration::from_millis(300))),
                ),
                Op::Insert {
                    parent: anchor,
                    child: overlay,
                    before: None,
                },
            ],
        );
    }
    c.commit();
    assert_eq!(c.overlays.len(), n as usize);
    assert_eq!(c.overlay_state.near.len(), n as usize);
    assert!(c.overlay_state.shown_overlays.is_empty());
    assert!(c.roots.is_empty());

    // Inserting and removing an unrelated view touches zero overlays.
    c.components.scroll_work.set(0);
    c.components.watch_work.set(0);
    apply(
        &mut c,
        vec![
            Op::Create {
                id: 9000,
                tag: Tag::View,
            },
            Op::Insert {
                parent: 4,
                child: 9000,
                before: None,
            },
        ],
    );
    assert!(!c.overlay_state.hosts_dirty);
    assert!(!c.overlay_state.listeners_dirty);
    c.commit();
    assert_eq!(c.components.scroll_work.get(), 0);
    assert_eq!(c.components.watch_work.get(), 0);

    apply(
        &mut c,
        vec![
            Op::Remove {
                parent: 4,
                child: 9000,
            },
            Op::Release { id: 9000 },
        ],
    );
    assert!(!c.overlay_state.hosts_dirty);
    assert!(!c.overlay_state.listeners_dirty);
    c.commit();
    assert_eq!(c.components.scroll_work.get(), 0);
    assert_eq!(c.components.watch_work.get(), 0);

    // Unmounting all dormant hints leaves every overlay collection empty.
    for i in 0..n {
        let anchor = 10 + i * 2;
        let overlay = anchor + 1;
        apply(
            &mut c,
            vec![
                Op::Remove {
                    parent: anchor,
                    child: overlay,
                },
                Op::Release { id: overlay },
                Op::Remove {
                    parent: 2,
                    child: anchor,
                },
                Op::Release { id: anchor },
            ],
        );
    }
    c.commit();
    assert!(c.overlays.is_empty());
    assert!(c.overlay_state.near.is_empty());
    assert!(c.overlay_state.shown_overlays.is_empty());
    assert!(c.overlay_state.active_hints.is_empty());
    assert!(c.overlay_state.hinting.is_empty());
}

#[test]
fn the_lists_own_lifecycle_events_never_reach_js_unless_it_listens() {
    let mut c = core();
    estimated_list(&mut c);
    apply(
        &mut c,
        vec![Op::SetProp {
            id: 2,
            prop: Prop::FollowEnd(Some(px(80.0)), false),
        }],
    );
    c.commit();
    let scroll = EventPayload::Scroll(point(px(0.0), px(4600.0)));
    // JS did not subscribe: the core consumed them (`component_event`'s
    // true short-circuits the engine's JS dispatch), and they drove the
    // ownership machine — drag, release, glide, rest.
    for kind in list::SCROLL_OWNERSHIP_EVENTS {
        assert!(
            c.component_event(2, kind, &scroll),
            "{kind:?} is the list's own"
        );
    }
    assert_eq!(ownership_of(&c, 2), list::ScrollOwnership::Idle);
    // With a JS listener the same events go on to JS as usual.
    apply(
        &mut c,
        vec![Op::Listen {
            id: 2,
            event: EventKind::ScrollDragStart,
            enabled: true,
        }],
    );
    c.commit();
    assert!(!c.component_event(2, EventKind::ScrollDragStart, &scroll));
    assert_eq!(ownership_of(&c, 2), list::ScrollOwnership::Dragging);
}

#[test]
fn watch_order_tree_paths_match_reference() {
    fn ref_tree_paths(
        c: &Core<FakeEngine>,
        top: Key,
        nodes: &[Option<NodeId>],
    ) -> Vec<Option<Vec<u32>>> {
        nodes
            .iter()
            .map(|node| {
                let mut key = node.and_then(|id| c.key(id).ok())?;
                let mut path = Vec::new();
                while key != top {
                    let parent = c.nodes[key as usize].parent;
                    if parent == NO_KEY {
                        return None;
                    }
                    let at = c.nodes[parent as usize]
                        .children
                        .iter()
                        .position(|&ch| ch == key)? as u32;
                    path.push(at);
                    key = parent;
                }
                path.reverse();
                Some(path)
            })
            .collect()
    }

    // Flat container of 2,000 children: in-order, reverse, shuffled, duplicates,
    // small slices, `top`, sibling of `top`, outside `top`, and `None`.
    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[]);
    add(&mut c, 4, Tag::View, ROOT_ID, &[]); // sibling of `top`
    let n = 2_000u32;
    let mut ids = Vec::with_capacity(n as usize);
    for i in 0..n {
        let id = 10 + i * 2;
        add(&mut c, id, Tag::View, 2, &[]);
        ids.push(Some(id));
    }
    c.commit().unwrap();
    let root_key = c.key(2).unwrap();

    for query in [
        ids[..1].to_vec(),
        ids[..3].to_vec(),
        vec![ids[2], ids[0], ids[1]],
        vec![ids[4], ids[2], ids[0]],
        vec![ids[0], ids[4], ids[2]],
        vec![ids[6], ids[4], ids[2], ids[0]],
        ids[..16].to_vec(),
        ids[..100].to_vec(),
        ids[n as usize - 3..].to_vec(),
        ids.clone(),
        ids.iter().rev().copied().collect(),
        vec![
            None,
            Some(2),
            Some(4),
            Some(ROOT_ID),
            ids[0],
            ids[0],
            ids[1999],
            ids[1998],
            Some(999_999),
        ],
    ] {
        assert_eq!(
            c.tree_paths(root_key, &query),
            ref_tree_paths(&c, root_key, &query)
        );
    }

    // Deterministic pseudo-random permutation over all 2,000 children exercises
    // the lazy map upgrade threshold and matches the reference walk.
    let mut shuffled = ids.clone();
    let mut seed = 0x51a7_c0de_1234_5678u64;
    for i in (1..shuffled.len()).rev() {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let j = ((seed >> 32) as usize) % (i + 1);
        shuffled.swap(i, j);
    }
    assert_eq!(
        c.tree_paths(root_key, &shuffled),
        ref_tree_paths(&c, root_key, &shuffled)
    );

    // Deep multi-row tree (100 rows x 4 items, 6 levels down): in-order and shuffled.
    let mut c2 = core();
    add(&mut c2, 2, Tag::View, ROOT_ID, &[]);
    let mut next_id = 10u32;
    let mut deep_ids = Vec::with_capacity(400);
    for _ in 0..100 {
        let mut parent = 2;
        for _ in 0..5 {
            let w = next_id;
            next_id += 2;
            add(&mut c2, w, Tag::View, parent, &[]);
            parent = w;
        }
        for _ in 0..4 {
            let item = next_id;
            next_id += 2;
            add(&mut c2, item, Tag::View, parent, &[]);
            deep_ids.push(Some(item));
        }
    }
    c2.commit().unwrap();
    let top2 = c2.key(2).unwrap();
    assert_eq!(
        c2.tree_paths(top2, &deep_ids),
        ref_tree_paths(&c2, top2, &deep_ids)
    );
    let mut deep_shuffled = deep_ids.clone();
    for i in (1..deep_shuffled.len()).rev() {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let j = ((seed >> 32) as usize) % (i + 1);
        deep_shuffled.swap(i, j);
    }
    assert_eq!(
        c2.tree_paths(top2, &deep_shuffled),
        ref_tree_paths(&c2, top2, &deep_shuffled)
    );
}

#[test]
fn watch_removals_preserve_id_order_across_gaps() {
    use std::{cell::Cell, rc::Rc};

    let mut c = core();
    add(&mut c, 2, Tag::View, ROOT_ID, &[]);
    let hits = Rc::new(Cell::new(0));
    let mut ids = Vec::new();
    for _ in 0..200 {
        let mut watches = c.components.executor.watches.borrow_mut();
        let hits = hits.clone();
        ids.push((
            watches.add(Rc::new(|| None), Rc::new(|_| {})),
            watches.add_focus(Rc::new(|| None), Rc::new(|_| {})),
            watches.add_measure(
                Rc::new(|| Some(2)),
                Rc::new(move |_, _| hits.set(hits.get() + 1)),
            ),
        ));
    }
    c.commit();
    assert_eq!(hits.get(), 200);
    let mut watches = c.components.executor.watches.borrow_mut();
    // Front, back, alternating middle entries, then the rest in order.
    for i in [0, 199]
        .into_iter()
        .chain((1..199).step_by(2))
        .chain((2..199).step_by(2))
    {
        let (scroll, focus, measure) = ids[i];
        assert_eq!(watches.remove(scroll).unwrap().id, scroll);
        assert_eq!(watches.remove_focus(focus).unwrap().id, focus);
        assert_eq!(watches.remove_measure(measure).unwrap().id, measure);
        assert!(watches.remove(scroll).is_none());
        assert!(watches.remove_focus(focus).is_none());
        assert!(watches.remove_measure(measure).is_none());
    }
    assert!(watches.list.is_empty() && watches.focus.is_empty() && watches.measures.is_empty());
}

/// `cargo test --release -p nsh-core --lib bench_watch_lookups -- --ignored --nocapture --test-threads=1`
#[test]
#[ignore]
fn bench_watch_lookups() {
    use std::{rc::Rc, time::Instant};

    fn make_flat(n: u32) -> (Core<FakeEngine>, Key, Vec<Option<NodeId>>) {
        let mut c = core();
        add(&mut c, 2, Tag::View, ROOT_ID, &[]);
        let mut ids = Vec::with_capacity(n as usize);
        for i in 0..n {
            let id = 10 + i * 2;
            add(&mut c, id, Tag::View, 2, &[]);
            ids.push(Some(id));
        }
        c.commit().unwrap();
        let top = c.key(2).unwrap();
        (c, top, ids)
    }

    fn make_rows(
        rows: usize,
        per_row: usize,
        depth: usize,
    ) -> (Core<FakeEngine>, Key, Vec<Option<NodeId>>) {
        let mut c = core();
        add(&mut c, 2, Tag::View, ROOT_ID, &[]);
        let mut next_id = 10u32;
        let mut ids = Vec::with_capacity(rows * per_row);
        for _ in 0..rows {
            let mut parent = 2;
            for _ in 0..depth.saturating_sub(1) {
                let w = next_id;
                next_id += 2;
                add(&mut c, w, Tag::View, parent, &[]);
                parent = w;
            }
            for _ in 0..per_row {
                let item = next_id;
                next_id += 2;
                add(&mut c, item, Tag::View, parent, &[]);
                ids.push(Some(item));
            }
        }
        c.commit().unwrap();
        let top = c.key(2).unwrap();
        (c, top, ids)
    }

    fn time_paths(c: &Core<FakeEngine>, top: Key, query: &[Option<NodeId>], iters: u32) -> f64 {
        let t = Instant::now();
        for _ in 0..iters {
            std::hint::black_box(c.tree_paths(top, query));
        }
        t.elapsed().as_secs_f64() * 1e6 / iters as f64
    }

    let (c4, top4, ids4) = make_flat(4);
    let (c3, top3, ids3) = make_flat(3);
    let (c8, top8, ids8) = make_flat(8);
    let (c16, top16, ids16) = make_flat(16);
    let (c100, top100, ids100) = make_flat(100);
    let (c2000, top2000, ids2000) = make_flat(2_000);
    let (cr12, topr12, idsr12) = make_rows(12, 1, 6);
    let (cr100, topr100, idsr100) = make_rows(100, 4, 6);

    let rev2000: Vec<_> = ids2000.iter().rev().copied().collect();
    let mut shuf2000 = ids2000.clone();
    let mut seed = 0x51a7_c0de_1234_5678u64;
    for i in (1..shuf2000.len()).rev() {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let j = ((seed >> 32) as usize) % (i + 1);
        shuf2000.swap(i, j);
    }

    for (name, c, top, query, iters) in [
        ("1of4", &c4, top4, &ids4[..1], 100_000),
        ("3of3", &c3, top3, &ids3[..], 100_000),
        ("8of8", &c8, top8, &ids8[..], 50_000),
        ("16of16", &c16, top16, &ids16[..], 25_000),
        ("100of100", &c100, top100, &ids100[..], 3_000),
        ("1of2000", &c2000, top2000, &ids2000[..1], 100_000),
        ("3of2000_last", &c2000, top2000, &ids2000[1997..], 10_000),
        ("12x1_d6", &cr12, topr12, &idsr12[..], 20_000),
        ("100x4_d6", &cr100, topr100, &idsr100[..], 1_000),
        ("2000_ord", &c2000, top2000, &ids2000[..], 100),
        ("2000_rev", &c2000, top2000, &rev2000[..], 100),
        ("2000_shuf", &c2000, top2000, &shuf2000[..], 100),
    ] {
        println!("{name}={:.5}us", time_paths(c, top, query, iters));
    }
    // Short watches may move backwards by more than one within a wide parent.
    for positions in [&[2, 0, 1][..], &[4, 2, 0], &[0, 4, 2], &[6, 4, 2, 0]] {
        let query: Vec<_> = positions.iter().map(|&i| ids2000[i]).collect();
        let us = time_paths(&c2000, top2000, &query, 100_000);
        println!("{positions:?}={us:.5}us");
    }

    // Measure watches moving (400).
    let mut cm = core();
    add(&mut cm, 2, Tag::View, ROOT_ID, &[]);
    for i in 0..400u32 {
        let id = 10 + i * 2;
        add(&mut cm, id, Tag::View, 2, &[]);
        cm.components
            .executor
            .watches
            .borrow_mut()
            .add_measure(Rc::new(move || Some(id)), Rc::new(|_, _| {}));
    }
    let t_m = Instant::now();
    cm.commit().unwrap();
    let measure_us = t_m.elapsed().as_secs_f64() * 1e6;

    // 400 watches added and removed in insertion order (FIFO).
    let t_fifo = Instant::now();
    for _ in 0..200 {
        let mut w = crate::element::watch::Watches::default();
        let mut wids = Vec::with_capacity(400);
        for i in 0..400u32 {
            wids.push(w.add_measure(Rc::new(move || Some(i)), Rc::new(|_, _| {})));
        }
        for wid in wids {
            std::hint::black_box(w.remove_measure(wid));
        }
    }
    let fifo_us = t_fifo.elapsed().as_secs_f64() * 1e6 / 200.0;

    println!("measure400={measure_us:.1}us fifo400={fifo_us:.2}us");
}
