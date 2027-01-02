//! Where the items of a list are in it (`list_places.rs`).

use super::*;
use crate::{
    AccessibilityRole as Role, element::Root, ops::Prop, prelude::*, props::AccessibilityProp,
};

fn role_op(id: NodeId, role: Role) -> Op {
    let prop = Prop::Accessibility(AccessibilityProp::Role(role));
    Op::SetProp { id, prop }
}

fn hidden_op(id: NodeId, hidden: bool) -> Op {
    let prop = Prop::Accessibility(AccessibilityProp::Hidden(hidden));
    Op::SetProp { id, prop }
}

/// Views as `(id, parent, role)`.
fn roles(c: &mut Core<FakeEngine>, views: &[(NodeId, NodeId, Role)]) {
    for &(id, parent, role) in views {
        let mut ops = vec![
            Op::Create { id, tag: Tag::View },
            role_op(id, role),
            Op::Insert {
                parent,
                child: id,
                before: None,
            },
        ];
        if role == Role::None {
            ops.remove(1);
        }
        apply(c, ops);
    }
}

fn place(c: &Core<FakeEngine>, id: NodeId) -> u32 {
    let node = &c.nodes[c.key(id).unwrap() as usize];
    let props = node.props.as_ref();
    props.map_or(0, |p| p.accessibility.list_place)
}

fn places<const N: usize>(c: &Core<FakeEngine>, ids: [NodeId; N]) -> [u32; N] {
    ids.map(|id| place(c, id))
}

/// The views whose props a commit mounted.
fn mounted(batch: Option<MountBatch>) -> Vec<NodeId> {
    let items = batch.map(|b| b.items).unwrap_or_default();
    let ids = items.iter().filter_map(|item| match item {
        MountItem::ViewProps { id, .. } => Some(*id),
        _ => None,
    });
    ids.collect()
}

const LIST: Role = Role::List;
const ITEM: Role = Role::ListItem;
const VIEW: Role = Role::None;

#[test]
fn an_item_has_its_place_in_the_nearest_list() {
    let mut c = core();
    roles(
        &mut c,
        &[
            (10, ROOT_ID, LIST),
            (11, 10, ITEM),
            (12, 10, VIEW),
            (13, 12, ITEM),
            (14, 12, ITEM),
            (15, 14, VIEW),
            (16, 15, LIST),
            (17, 16, ITEM),
            (18, 16, ITEM),
            (19, 10, Role::Header),
            (20, 10, ITEM),
            // In no list: right in an item, and in nothing.
            (21, 20, ITEM),
            (22, ROOT_ID, ITEM),
            // Without items.
            (23, ROOT_ID, LIST),
        ],
    );
    c.commit();
    assert_eq!(places(&c, [11, 13, 14, 20]), [1, 2, 3, 4]);
    assert_eq!(places(&c, [17, 18]), [1, 2]);
    assert_eq!(places(&c, [10, 16, 23]), [4, 2, 0]);
    assert_eq!(places(&c, [12, 15, 19, 21, 22]), [0; 5]);
}

#[test]
fn a_browser_counts_the_items_itself() {
    let mut c = core();
    let mut env = c.components.environment;
    env.os = crate::platform::Os::Web;
    c.set_environment(env);
    roles(&mut c, &[(10, ROOT_ID, LIST), (11, 10, ITEM)]);
    c.commit();
    assert_eq!(places(&c, [10, 11]), [0, 0]);
}

#[test]
fn an_item_that_comes_goes_or_is_hidden_moves_those_after_it() {
    let mut c = core();
    roles(
        &mut c,
        &[(10, ROOT_ID, LIST), (11, 10, ITEM), (12, 10, ITEM)],
    );
    c.commit();
    // At the end, only the new item and the count of the list change.
    roles(&mut c, &[(13, 10, VIEW), (14, 13, ITEM)]);
    let mut ids = mounted(c.commit());
    ids.sort_unstable();
    assert_eq!(ids, [10, 14]);
    assert_eq!(places(&c, [10, 11, 12, 14]), [3, 1, 2, 3]);

    apply(&mut c, vec![hidden_op(11, true)]);
    c.commit();
    assert_eq!(places(&c, [10, 12, 14]), [2, 1, 2]);
    apply(&mut c, vec![hidden_op(11, false), class_op(12, "hidden")]);
    c.commit();
    assert_eq!(places(&c, [10, 11, 14]), [2, 1, 2]);
    apply(&mut c, vec![class_op(12, "flex")]);
    c.commit();
    assert_eq!(places(&c, [10, 11, 12, 14]), [3, 1, 2, 3]);

    // The view around an item, moved to the front and then out of the list.
    let (child, before) = (13, Some(11));
    let parent = 10;
    apply(
        &mut c,
        vec![Op::Insert {
            parent,
            child,
            before,
        }],
    );
    c.commit();
    assert_eq!(places(&c, [10, 14, 11, 12]), [3, 1, 2, 3]);
    let (parent, before) = (ROOT_ID, None);
    apply(
        &mut c,
        vec![Op::Insert {
            parent,
            child,
            before,
        }],
    );
    c.commit();
    assert_eq!(places(&c, [10, 14, 11, 12]), [2, 0, 1, 2]);

    // A list that is none any more leaves its items to the one around it.
    roles(&mut c, &[(20, 12, LIST), (21, 20, ITEM)]);
    c.commit();
    assert_eq!(places(&c, [20, 21]), [1, 1]);
    apply(&mut c, vec![role_op(12, VIEW), role_op(20, VIEW)]);
    c.commit();
    assert_eq!(places(&c, [10, 11, 12, 20, 21]), [2, 1, 0, 0, 2]);
    // An item around one leaves it in no list.
    apply(&mut c, vec![role_op(20, ITEM)]);
    c.commit();
    assert_eq!(places(&c, [10, 11, 20, 21]), [2, 1, 2, 0]);
}

/// The items before one added at the end are not looked at again: how many a
/// list right before it has is not a place to go on from.
#[test]
fn an_item_added_at_the_end_follows_those_before_it() {
    let mut c = core();
    roles(
        &mut c,
        &[
            (10, ROOT_ID, LIST),
            (11, 10, ITEM),
            (12, 10, LIST),
            (13, 12, ITEM),
            (14, 12, ITEM),
            (15, 12, ITEM),
        ],
    );
    c.commit();
    assert_eq!(places(&c, [10, 11, 12]), [1, 1, 3]);
    roles(&mut c, &[(16, 10, ITEM), (17, 10, ITEM)]);
    c.commit();
    assert_eq!(places(&c, [10, 11, 16, 17]), [3, 1, 2, 3]);
    // The last one made again, as the text in it grows, and one after it.
    let (parent, child) = (10, 17);
    apply(&mut c, vec![Op::Remove { parent, child }]);
    roles(&mut c, &[(18, 10, ITEM), (19, 10, ITEM)]);
    c.commit();
    assert_eq!(places(&c, [10, 16, 18, 19]), [4, 2, 3, 4]);

    // A view around items that became their list, hidden and shown.
    roles(&mut c, &[(20, 10, VIEW), (21, 20, ITEM), (22, 20, ITEM)]);
    c.commit();
    assert_eq!(places(&c, [10, 21, 22]), [6, 5, 6]);
    apply(&mut c, vec![role_op(20, LIST)]);
    c.commit();
    apply(&mut c, vec![hidden_op(20, true)]);
    c.commit();
    apply(&mut c, vec![hidden_op(20, false)]);
    c.commit();
    assert_eq!(places(&c, [10, 20, 21, 22]), [4, 2, 1, 2]);
}

/// As Android's `TextView` has them: each item in a view of its own.
#[test]
fn items_in_plain_views_follow_each_other() {
    let mut c = core();
    let rows = [(10, ROOT_ID, LIST), (11, 10, VIEW), (12, 11, ITEM)];
    roles(&mut c, &rows);
    roles(&mut c, &[(13, 10, VIEW), (14, 13, ITEM)]);
    c.commit();
    // Two at the end at once.
    roles(&mut c, &[(15, 10, VIEW), (16, 15, ITEM)]);
    roles(&mut c, &[(17, 10, VIEW), (18, 17, ITEM)]);
    let mut ids = mounted(c.commit());
    ids.sort_unstable();
    assert_eq!(ids, [10, 16, 18]);
    assert_eq!(places(&c, [10, 12, 14, 16, 18]), [4, 1, 2, 3, 4]);
    // At the end of its view, which is not the last.
    roles(&mut c, &[(19, 13, ITEM)]);
    c.commit();
    assert_eq!(places(&c, [10, 12, 14, 19, 16, 18]), [5, 1, 2, 3, 4, 5]);
    // An item goes, and then the view that was around it.
    let gone = [(13, 14), (13, 19), (10, 13)];
    let gone = gone.map(|(parent, child)| Op::Remove { parent, child });
    apply(&mut c, gone.into());
    c.commit();
    assert_eq!(places(&c, [10, 12, 16, 18]), [3, 1, 2, 3]);
}

thread_local! {
    static ROWS: Cell<Option<Signal<Vec<u32>>>> = const { Cell::new(None) };
}

#[component]
fn LongList() -> impl IntoElement {
    let rows = signal((0..200).collect::<Vec<u32>>());
    ROWS.set(Some(rows));
    scroll()
        .size_full()
        .child(view().role(LIST).test_id("list").child(each(
            move || rows.get(),
            |row| *row,
            |row, _| {
                let id = row.with_untracked(|row| format!("row-{row}"));
                view().role(ITEM).test_id(&id).h(px(44.0))
            },
        )))
}

/// The place of the view with `test_id`, once its row is rendered.
fn place_of(c: &Core<FakeEngine>, test_id: &str) -> Option<u32> {
    c.nodes.iter().find_map(|(_, node)| {
        let props = node.props.as_ref()?;
        let named = props.test_id.as_deref() == Some(test_id);
        named.then_some(props.accessibility.list_place)
    })
}

#[test]
fn rows_that_get_their_items_later_are_counted_in_order() {
    let mut c = core();
    roles(&mut c, &[(10, ROOT_ID, LIST)]);
    let rows: [NodeId; 30] = std::array::from_fn(|i| 20 + i as NodeId);
    let items = rows.map(|row| row + 100);
    roles(&mut c, &rows.map(|row| (row, 10, VIEW)));
    c.commit();
    // The last ones first, then the rest in one round.
    for i in (20..30).rev() {
        roles(&mut c, &[(items[i], rows[i], ITEM)]);
        c.commit();
    }
    assert_eq!(places(&c, [10, items[20], items[29]]), [10, 1, 10]);
    for i in 0..20 {
        roles(&mut c, &[(items[i], rows[i], ITEM)]);
    }
    c.commit();
    let want: [u32; 30] = std::array::from_fn(|i| i as u32 + 1);
    assert_eq!(places(&c, items), want);
    assert_eq!(place(&c, 10), 30);
}

#[test]
fn rows_not_rendered_yet_count_as_items() {
    let mut c = core();
    c.mount_root(&Root::of::<LongList>());
    c.commit();
    assert_eq!(place_of(&c, "row-199"), None);
    assert_eq!(place_of(&c, "list"), Some(200));
    assert_eq!(place_of(&c, "row-3"), Some(4));
    {
        let _entered = c.components.runtime.enter();
        ROWS.get().unwrap().set((1..200).collect());
    }
    c.commit();
    assert_eq!(place_of(&c, "list"), Some(199));
    assert_eq!(place_of(&c, "row-3"), Some(3));
}

#[test]
fn rows_of_a_virtualized_list_have_no_place() {
    let mut c = core();
    thousand_rows(&mut c);
    c.commit();
    let (mut next_id, mut cells) = (100, Vec::new());
    render_binds(&mut c, &mut next_id, &mut cells, 50.0);
    assert!(!cells.is_empty());
    let list = c.nodes[c.lists[0] as usize].id;
    let mut ops = vec![role_op(list, LIST)];
    ops.extend(cells.iter().map(|&id| role_op(id, ITEM)));
    apply(&mut c, ops);
    c.commit();
    assert!(cells.iter().chain([&list]).all(|&id| place(&c, id) == 0));
}
