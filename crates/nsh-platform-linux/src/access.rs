//! Accessibility: GTK accessible roles, labels and states from the views'
//! `ViewProps` and text.
//!
//! GTK exposes widgets to assistive technologies (AT-SPI) through
//! `GtkAccessible`; every [`NshView`] is one. Each view gets:
//!
//! - a role ([`role_for`]): the `accessibilityRole`'s, `Label` for text
//!   views, `Button` for views with press handlers, `Img` for labelled
//!   images, `Group` for other labelled views (GTK names no generic
//!   element), `Generic` otherwise;
//! - its label (`accessibilityLabel`, or a text view's text; GTK computes
//!   the name of buttons, links, headings, ... without a label from the
//!   text inside them), its description (`accessibilityDescription` and
//!   `accessibilityHint`), its value
//!   (`accessibilityValue`: a range for range roles, else read as part of
//!   the description) and its states (`accessibilityState`,
//!   `accessibilityElementsHidden`, which hides the subtree, and
//!   `visibility: hidden`, which does too, as in a browser);
//! - its `testID` as the widget name (what GTK Inspector shows);
//! - press handlers and app-drawn window controls as the parameterless `nsh.activate`
//!   action, exposed by GTK through AT-SPI's Action interface.
//!
//! Not yet supported: `accessible={true}` grouping (children stay
//! separate elements; buttons still read the text inside them) and live
//! regions, which are emulated by announcing a changed label or text
//! (`gtk_accessible_announce`).
//!
//! Every update is diffed against what was last given to GTK
//! ([`Applied`]): `ViewProps` also carries touch properties, and `Text`
//! items come again on every relayout.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use gtk4::{self as gtk, AccessibleRole as Gtk, accessible, prelude::*};
use nsh_core::{
    Accessibility, AccessibilityRole as Role, AttributedText, Checked, EventKind, EventMask,
    LiveRegion, MountBatch, MountItem, NodeId, ViewKind, ViewStyle,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{surface::Surface, view::NshView};

/// Views with `accessibilityControls` or `accessibilityActiveDescendant`
/// relations on one surface, applied at the end of each batch once every
/// widget and input editor exists.
///
/// GTK 4.22's AT-SPI bridge does not export `ActiveDescendant` changes, so
/// [`crate::app::initial_environment`] keeps `reads_active_descendants` false
/// until GTK bridges it while `GtkATContext` still tracks the relation here.
#[derive(Default)]
pub(crate) struct Relations {
    /// Views whose `accessibilityControls` is currently non-empty.
    controllers: FxHashSet<NodeId>,
    /// Controllers whose GTK `CONTROLS` relation needs to be re-applied.
    changed: FxHashSet<NodeId>,
    /// Targets created, deleted, or whose input editor changed in this batch.
    rebound: FxHashSet<NodeId>,
    /// Any subtree visibility or mount change requires re-evaluating relations.
    refresh_all: bool,
    /// Views whose `accessibilityActiveDescendant` is currently `Some`,
    /// mapped to their target `NodeId`.
    active_descendant: FxHashMap<NodeId, NodeId>,
    /// Views whose GTK `ACTIVE_DESCENDANT` relation needs to be re-applied.
    active_changed: FxHashSet<NodeId>,
}

/// Whether `view` is mounted and visible to assistive technologies as a
/// `CONTROLS` target.
fn is_target_exposed(view: &NshView) -> bool {
    if view.id() != nsh_core::ROOT_ID && view.parent().is_none() {
        return false;
    }
    let mut at = Some(view.clone());
    while let Some(v) = at {
        let Ok(s) = v.try_state() else {
            return false;
        };
        if !v.is_visible()
            || s.style.hidden
            || s.props.accessibility.hidden
            || s.live.as_ref().is_some_and(|live| live.dying())
            || (v == *view && s.props.accessibility.accessible == Some(false))
        {
            return false;
        }
        drop(s);
        at = v.parent_view();
    }
    true
}

/// Applies the `CONTROLS` and `ACTIVE_DESCENDANT` relations changed in the batch.
pub(crate) fn end_batch(surface: &Surface, views: &FxHashMap<NodeId, NshView>) {
    let (changed, active_changed) = {
        let mut rel_guard = surface.relations.borrow_mut();
        let rel = &mut *rel_guard;
        if std::mem::take(&mut rel.refresh_all) {
            rel.rebound.clear();
            rel.changed.extend(rel.controllers.iter().copied());
            rel.active_changed
                .extend(rel.active_descendant.keys().copied());
        } else if !rel.rebound.is_empty() {
            let rebound = std::mem::take(&mut rel.rebound);
            let matched: Vec<NodeId> = rel
                .controllers
                .iter()
                .copied()
                .filter(|id| {
                    !rel.changed.contains(id)
                        && views.get(id).is_some_and(|v| {
                            v.state()
                                .props
                                .accessibility
                                .controls
                                .iter()
                                .any(|t| rebound.contains(t))
                        })
                })
                .collect();
            rel.changed.extend(matched);
            let active_matched: Vec<NodeId> = rel
                .active_descendant
                .iter()
                .filter_map(|(&source, &target)| {
                    (!rel.active_changed.contains(&source) && rebound.contains(&target))
                        .then_some(source)
                })
                .collect();
            rel.active_changed.extend(active_matched);
        }
        if rel.changed.is_empty() && rel.active_changed.is_empty() {
            return;
        }
        (
            rel.changed.drain().collect::<Vec<_>>(),
            rel.active_changed.drain().collect::<Vec<_>>(),
        )
    };
    let accessible = |view: &NshView| -> gtk::Accessible {
        crate::text_input::text_box(view)
            .map_or_else(|| view.clone().upcast(), |text_box| text_box.upcast())
    };
    for id in changed {
        if let Some(view) = views.get(&id) {
            let source = accessible(view);
            let targets: Vec<_> = view
                .state()
                .props
                .accessibility
                .controls
                .iter()
                .filter_map(|target| {
                    views
                        .get(target)
                        .filter(|v| is_target_exposed(v))
                        .map(accessible)
                })
                .collect();
            if targets.is_empty() {
                source.reset_relation(gtk::AccessibleRelation::Controls);
            } else {
                let refs: Vec<_> = targets.iter().collect();
                source.update_relation(&[accessible::Relation::Controls(&refs)]);
            }
        }
    }
    for id in active_changed {
        if let Some(view) = views.get(&id) {
            let source = accessible(view);
            let target_id = view.state().props.accessibility.active_descendant;
            let target = target_id
                .and_then(|target_id| views.get(&target_id))
                .filter(|v| is_target_exposed(v))
                .map(accessible);
            match target {
                Some(target) => {
                    source.update_relation(&[accessible::Relation::ActiveDescendant(&target)]);
                }
                None => {
                    source.reset_relation(gtk::AccessibleRelation::ActiveDescendant);
                }
            }
        }
    }
}

/// Marks tracked relations for refresh after a subtree mount, removal, or
/// visibility change.
pub(crate) fn tree_changed(surface: &Surface) {
    let mut rel = surface.relations.borrow_mut();
    if !rel.controllers.is_empty() || !rel.active_descendant.is_empty() {
        rel.refresh_all = true;
    }
}

/// Forgets a deleted view's pending relation tracking and marks any
/// sources targeting it for refresh.
pub(crate) fn deleted(surface: &Surface, id: NodeId) {
    let mut rel = surface.relations.borrow_mut();
    // Asked for every deleted view: an empty set still hashes the id.
    if !rel.controllers.is_empty() {
        rel.controllers.remove(&id);
    }
    if !rel.changed.is_empty() {
        rel.changed.remove(&id);
    }
    if !rel.active_descendant.is_empty() {
        rel.active_descendant.remove(&id);
    }
    if !rel.active_changed.is_empty() {
        rel.active_changed.remove(&id);
    }
    if !rel.controllers.is_empty() || !rel.active_descendant.is_empty() {
        rel.rebound.insert(id);
    }
}

/// Clears all tracked `CONTROLS` relations when the surface stops.
pub(crate) fn reset(surface: &Surface) {
    *surface.relations.borrow_mut() = Relations::default();
}

/// What was last given to GTK for one view.
#[derive(Debug, Default)]
pub(crate) struct Applied {
    /// The native action, allocated for a press handler or app-drawn window control.
    activation: Option<ActivationGroup>,
    /// The applied description; `None` until the first update.
    spec: Option<Box<Spec>>,
    /// The text a text view's label was taken from.
    text: Option<Arc<AttributedText>>,
    /// The `testID` set as the widget name.
    test_id: Option<Arc<str>>,
    /// Controlled views last queued for GTK's `CONTROLS` relation.
    controls: Vec<NodeId>,
    /// Last `accessible` flag observed for `CONTROLS` target exposure refreshes.
    accessible: Option<bool>,
}

const FLAG_DISABLED: u8 = 1 << 0;
const FLAG_SELECTED: u8 = 1 << 1;
const FLAG_BUSY: u8 = 1 << 2;
const FLAG_INVALID: u8 = 1 << 3;
const FLAG_HIDDEN: u8 = 1 << 4;
const FLAG_HAS_POPUP: u8 = 1 << 5;
const FLAG_REQUIRED: u8 = 1 << 6;
const STATE_FLAGS: u8 = FLAG_DISABLED | FLAG_SELECTED | FLAG_BUSY | FLAG_INVALID | FLAG_HIDDEN;

/// Everything set on a view's `GtkAccessible`.
#[derive(Debug, Clone, PartialEq)]
struct Spec {
    role: Gtk,
    label: Option<String>,
    description: Option<String>,
    /// Min, max, now and text of a range.
    range: Option<Range>,
    /// `Pressed` for buttons (toggle buttons, as ARIA's `aria-pressed`:
    /// `accessibilityState.pressed`, else `checked`; GTK's `ToggleButton`
    /// role would lose the name computed from the content), `Checked` for
    /// the rest.
    checked: Option<Checked>,
    /// A heading's level, a tree item's depth (`accessibilityLevel`).
    level: Option<u32>,
    /// An item's place in its list, or how many items a list has; 0 none
    /// ([`nsh_core::ViewProps::list_place`]).
    list_place: u32,
    /// Orientation of a tab list, toolbar, slider or splitter (`aria-orientation`).
    orientation: Option<nsh_core::geometry::Axis>,
    expanded: Option<bool>,
    /// Packed boolean accessibility flags (`FLAG_*`).
    flags: u8,
}

impl Spec {
    fn flag(&self, bit: u8) -> bool {
        self.flags & bit != 0
    }
}

/// The value of a range role.
#[derive(Debug, Clone, PartialEq)]
struct Range {
    min: Option<f32>,
    max: Option<f32>,
    now: Option<f32>,
    text: Option<Arc<str>>,
}

thread_local! {
    /// The roles of the views the batch being applied creates
    /// ([`prepare`]), taken when they are created ([`created`]).
    static PENDING: RefCell<FxHashMap<NodeId, Gtk>> = RefCell::default();
}

gtk::glib::wrapper! {
    /// Private AT action: GTK's AT-SPI bridge queries admission on every call.
    /// This is not a signal-driven GtkActionable binding: no enabled state is cached.
    pub(crate) struct ActivationGroup(ObjectSubclass<activation_group::Group>) @implements gtk::gio::ActionGroup;
}

impl ActivationGroup {
    fn new(surface: &Rc<Surface>, view: &NshView) -> Self {
        use gtk::glib::subclass::prelude::*;
        let group: Self = gtk::glib::Object::new();
        assert!(
            group
                .imp()
                .target
                .set((Rc::downgrade(surface), view.downgrade()))
                .is_ok()
        );
        group
    }

    fn has_custom(&self) -> bool {
        use gtk::glib::subclass::prelude::*;
        self.imp().has_custom.get()
    }

    fn connect_map_handlers(
        &self,
        surface: &Rc<Surface>,
        view: &NshView,
    ) -> (gtk::glib::SignalHandlerId, gtk::glib::SignalHandlerId) {
        let weak_surface = Rc::downgrade(surface);
        let weak_group = self.downgrade();
        let map_id = view.connect_map(move |v| {
            if let (Some(surface), Some(group)) = (weak_surface.upgrade(), weak_group.upgrade()) {
                group.sync(&surface, v);
            }
        });
        let weak_surface = Rc::downgrade(surface);
        let weak_group = self.downgrade();
        let unmap_id = view.connect_unmap(move |v| {
            if let (Some(surface), Some(group)) = (weak_surface.upgrade(), weak_group.upgrade()) {
                group.sync(&surface, v);
            }
        });
        (map_id, unmap_id)
    }

    fn init_custom(&self, surface: &Rc<Surface>, view: &NshView) {
        use gtk::glib::subclass::prelude::*;
        let Some(mut state) = activation_group::snapshot_state(surface, view) else {
            return;
        };
        state.map_handlers = Some(self.connect_map_handlers(surface, view));
        let imp = self.imp();
        *imp.custom.borrow_mut() = Some(Box::new(state));
        imp.has_custom.set(true);
    }

    fn sync(&self, surface: &Rc<Surface>, view: &NshView) {
        use gtk::glib::subclass::prelude::*;
        let (offers_press_or_control, listens_custom, actions_empty) = {
            let Ok(s) = view.try_state() else {
                return;
            };
            (
                s.events.contains(EventKind::Press) || s.props.window_control.is_some(),
                s.events.contains(EventKind::AccessibilityAction),
                s.props.accessibility.actions.is_empty(),
            )
        };
        let imp = self.imp();
        let needs_diff = {
            let cur_guard = imp.custom.borrow();
            match cur_guard.as_deref() {
                None => !actions_empty,
                Some(cur) => {
                    if actions_empty
                        && cur.actions.is_empty()
                        && !offers_press_or_control
                        && !cur.offers_activate
                    {
                        false
                    } else {
                        let Ok(s) = view.try_state() else {
                            return;
                        };
                        let names_match = activation_group::raw_names_match(
                            &cur.raw_names,
                            &s.props.accessibility.actions,
                        );
                        drop(s);
                        if names_match
                            && offers_press_or_control == cur.offers_press_or_control
                            && listens_custom == cur.listens_custom
                        {
                            let interactable = is_interactable_inner(surface, view, false);
                            interactable != cur.interactable
                        } else {
                            true
                        }
                    }
                }
            }
        };
        if !needs_diff {
            return;
        }
        let Some(mut next) = activation_group::snapshot_state(surface, view) else {
            return;
        };
        let (removed, added, toggled, disconnect_handlers) = {
            let mut cur_slot = imp.custom.borrow_mut();
            let (
                old_offers_activate,
                old_activate_enabled,
                old_custom_enabled,
                old_actions,
                existing_handlers,
            ) = match cur_slot.as_mut() {
                Some(cur) => (
                    cur.offers_activate,
                    cur.activate_enabled,
                    cur.custom_enabled,
                    cur.actions.as_slice(),
                    cur.map_handlers.take(),
                ),
                None => (true, next.activate_enabled, false, &[][..], None),
            };
            let old_names = activation_group::action_names(old_offers_activate, old_actions);
            let new_names = activation_group::action_names(next.offers_activate, &next.actions);
            let removed: Vec<String> = old_names
                .iter()
                .filter(|n| !new_names.contains(n))
                .cloned()
                .collect();
            let added: Vec<String> = new_names
                .iter()
                .filter(|n| !old_names.contains(n))
                .cloned()
                .collect();
            let toggled: Vec<(String, bool)> = new_names
                .iter()
                .filter(|n| old_names.contains(n))
                .filter_map(|n| {
                    let (old_on, new_on) = if n == "activate" {
                        (old_activate_enabled, next.activate_enabled)
                    } else {
                        (old_custom_enabled, next.custom_enabled)
                    };
                    (old_on != new_on).then(|| (n.clone(), new_on))
                })
                .collect();
            let disconnect_handlers = if next.actions.is_empty() {
                if next.offers_activate {
                    *cur_slot = None;
                    imp.has_custom.set(false);
                } else {
                    *cur_slot = Some(Box::new(next));
                    imp.has_custom.set(true);
                }
                existing_handlers
            } else {
                next.map_handlers = existing_handlers;
                *cur_slot = Some(Box::new(next));
                imp.has_custom.set(true);
                None
            };
            (removed, added, toggled, disconnect_handlers)
        };
        if let Some((map_id, unmap_id)) = disconnect_handlers {
            view.disconnect(map_id);
            view.disconnect(unmap_id);
        } else if imp.has_custom.get() {
            let needs_connect = imp
                .custom
                .borrow()
                .as_deref()
                .is_some_and(|s| !s.actions.is_empty() && s.map_handlers.is_none());
            if needs_connect {
                let handlers = self.connect_map_handlers(surface, view);
                if let Some(state) = imp.custom.borrow_mut().as_deref_mut() {
                    state.map_handlers = Some(handlers);
                }
            }
        }
        for name in removed {
            self.action_removed(&name);
        }
        for name in added {
            self.action_added(&name);
        }
        for (name, enabled) in toggled {
            self.action_enabled_changed(&name, enabled);
        }
    }
}

mod activation_group {
    use std::{
        cell::{Cell, OnceCell, RefCell},
        rc::Weak,
    };

    use gio::subclass::prelude::*;
    use gtk::{gio, glib};

    use super::*;

    // GTK4 `gio::ActionGroup` exposes action names only; there is no per-instance
    // localized label field alongside each action name.
    #[derive(Clone, PartialEq, Eq)]
    pub(super) struct CustomAction {
        pub(super) gio_name: String,
        pub(super) original_name: String,
    }

    pub(super) struct CustomState {
        pub(super) offers_press_or_control: bool,
        pub(super) listens_custom: bool,
        pub(super) interactable: bool,
        pub(super) offers_activate: bool,
        pub(super) activate_enabled: bool,
        pub(super) custom_enabled: bool,
        pub(super) raw_names: Vec<Arc<str>>,
        pub(super) actions: Vec<CustomAction>,
        pub(super) map_handlers: Option<(glib::SignalHandlerId, glib::SignalHandlerId)>,
    }

    pub(super) fn raw_names_match(
        cached: &[Arc<str>],
        current: &[nsh_core::AccessibilityActionDef],
    ) -> bool {
        cached.len() == current.len()
            && cached
                .iter()
                .zip(current.iter())
                .all(|(a, b)| Arc::ptr_eq(a, &b.name) || a.as_ref() == b.name.as_ref())
    }

    /// Maps an arbitrary `AccessibilityActionDef.name` to a valid GLib action
    /// name (`[A-Za-z0-9.-]+`, non-empty) deterministically while preserving
    /// `"activate"` directly.
    pub(super) fn gio_action_name(name: &str) -> String {
        if name == "activate"
            || (!name.is_empty()
                && !name.starts_with("x-")
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.'))
        {
            name.to_owned()
        } else {
            use std::fmt::Write;
            let mut out = String::with_capacity(2 + name.len() * 2);
            out.push_str("x-");
            for b in name.bytes() {
                let _ = write!(out, "{b:02x}");
            }
            out
        }
    }

    pub(super) fn action_names(offers_activate: bool, actions: &[CustomAction]) -> Vec<String> {
        let mut names = Vec::with_capacity(actions.len() + usize::from(offers_activate));
        if offers_activate && !actions.iter().any(|a| a.gio_name == "activate") {
            names.push("activate".to_owned());
        }
        for action in actions {
            names.push(action.gio_name.clone());
        }
        names
    }

    pub(super) fn snapshot_state(surface: &Surface, view: &NshView) -> Option<CustomState> {
        let (offers_press_or_control, listens_custom, raw_names) = {
            let s = view.try_state().ok()?;
            (
                s.events.contains(EventKind::Press) || s.props.window_control.is_some(),
                s.events.contains(EventKind::AccessibilityAction),
                s.props
                    .accessibility
                    .actions
                    .iter()
                    .map(|a| a.name.clone())
                    .collect::<Vec<_>>(),
            )
        };
        let mut seen = FxHashSet::default();
        let mut actions = Vec::with_capacity(raw_names.len());
        for name in &raw_names {
            let gio_name = gio_action_name(name);
            if seen.insert(gio_name.clone()) {
                actions.push(CustomAction {
                    gio_name,
                    original_name: name.as_ref().to_owned(),
                });
            }
        }
        let has_custom_activate = actions.iter().any(|a| a.gio_name == "activate");
        let offers_activate = offers_press_or_control || has_custom_activate;
        let interactable = is_interactable_inner(surface, view, false);
        let activate_enabled =
            (offers_press_or_control || (has_custom_activate && listens_custom)) && interactable;
        let custom_enabled = interactable && listens_custom;
        Some(CustomState {
            offers_press_or_control,
            listens_custom,
            interactable,
            offers_activate,
            activate_enabled,
            custom_enabled,
            raw_names,
            actions,
            map_handlers: None,
        })
    }

    #[derive(Default)]
    pub(crate) struct Group {
        pub(super) target: OnceCell<(Weak<Surface>, glib::WeakRef<NshView>)>,
        pub(super) has_custom: Cell<bool>,
        pub(super) custom: RefCell<Option<Box<CustomState>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Group {
        const NAME: &'static str = "NshActivationGroup";
        type Type = ActivationGroup;
        type Interfaces = (gio::ActionGroup,);
    }

    impl ObjectImpl for Group {}

    impl Group {
        fn target(&self) -> Option<(Rc<Surface>, NshView)> {
            let (surface, view) = self.target.get()?;
            Some((surface.upgrade()?, view.upgrade()?))
        }

        fn enabled(&self) -> bool {
            self.target()
                .is_some_and(|(surface, view)| can_activate(&surface, &view))
        }
    }

    impl ActionGroupImpl for Group {
        fn list_actions(&self) -> Vec<String> {
            if !self.has_custom.get() {
                return vec!["activate".into()];
            }
            let custom = self.custom.borrow();
            match custom.as_deref() {
                Some(state) => action_names(state.offers_activate, &state.actions),
                None => vec!["activate".into()],
            }
        }
        // Keep `"activate"` owned locally even when blocked: do not fall through to a parent.
        fn has_action(&self, name: &str) -> bool {
            if name == "activate" {
                return true;
            }
            if !self.has_custom.get() {
                return false;
            }
            self.custom
                .borrow()
                .as_deref()
                .is_some_and(|state| state.actions.iter().any(|a| a.gio_name == name))
        }
        fn query_action(
            &self,
            name: &str,
        ) -> Option<(
            bool,
            Option<glib::VariantType>,
            Option<glib::VariantType>,
            Option<glib::Variant>,
            Option<glib::Variant>,
        )> {
            if !self.has_custom.get() {
                return (name == "activate").then(|| (self.enabled(), None, None, None, None));
            }
            if name == "activate" {
                let has_custom_activate =
                    self.custom.borrow().as_deref().is_some_and(|state| {
                        state.actions.iter().any(|a| a.gio_name == "activate")
                    });
                let enabled = self.target().is_some_and(|(surface, view)| {
                    if has_custom_activate {
                        let listens_custom_activate = view.try_state().is_ok_and(|s| {
                            s.events.contains(EventKind::AccessibilityAction)
                                && s.props
                                    .accessibility
                                    .actions
                                    .iter()
                                    .any(|a| gio_action_name(&a.name) == "activate")
                        });
                        (listens_custom_activate && is_interactable(&surface, &view))
                            || can_activate(&surface, &view)
                    } else {
                        can_activate(&surface, &view)
                    }
                });
                return Some((enabled, None, None, None, None));
            }
            let is_known = self
                .custom
                .borrow()
                .as_deref()
                .is_some_and(|state| state.actions.iter().any(|a| a.gio_name == name));
            is_known.then(|| {
                let enabled = self.target().is_some_and(|(surface, view)| {
                    let listens = view
                        .try_state()
                        .is_ok_and(|s| s.events.contains(EventKind::AccessibilityAction));
                    listens && is_interactable(&surface, &view)
                });
                (enabled, None, None, None, None)
            })
        }
        fn change_action_state(&self, _: &str, _: &glib::Variant) {}
        fn activate_action(&self, name: &str, parameter: Option<&glib::Variant>) {
            if parameter.is_some() {
                return;
            }
            let Some((surface, view)) = self.target() else {
                return;
            };
            if !self.has_custom.get() {
                if name == "activate" {
                    activate(&surface, &view);
                }
                return;
            }
            let custom_original = self.custom.borrow().as_deref().and_then(|state| {
                state
                    .actions
                    .iter()
                    .find(|a| a.gio_name == name)
                    .map(|a| a.original_name.clone())
            });
            if let Some(original_name) = custom_original {
                let (id, listens) = match view.try_state() {
                    Ok(s) => (s.id, s.events.contains(EventKind::AccessibilityAction)),
                    Err(_) => return,
                };
                if listens {
                    if !is_interactable(&surface, &view) {
                        return;
                    }
                    surface.event(
                        id,
                        EventKind::AccessibilityAction,
                        nsh_core::EventPayload::Map(vec![(
                            "actionName",
                            nsh_core::PayloadValue::Str(original_name),
                        )]),
                    );
                } else if name == "activate" {
                    activate(&surface, &view);
                }
            } else if name == "activate" {
                activate(&surface, &view);
            }
        }
    }
}

/// A batch is about to be applied: finds the roles of the views it
/// creates.
///
/// GTK keeps a widget's role once its AT context is realized, and an
/// assistive technology that watches the window realizes it as soon as
/// the view is inserted, which comes before its props in a batch. Views
/// get their role when they are created instead, before anything sees
/// them.
pub(crate) fn prepare(batch: &MountBatch) {
    let mut drafts: FxHashMap<NodeId, (ViewKind, Option<&nsh_core::ViewProps>, bool)> =
        FxHashMap::default();
    for item in &batch.items {
        match item {
            MountItem::Create { id, kind } => {
                drafts.insert(*id, (*kind, None, false));
            }
            MountItem::ViewProps { id, props } => {
                if let Some(d) = drafts.get_mut(id) {
                    d.1 = Some(props);
                }
            }
            MountItem::Events { id, events } => {
                if let Some(d) = drafts.get_mut(id) {
                    d.2 = has_press_role(*events);
                }
            }
            _ => {}
        }
    }
    if drafts.is_empty() {
        return;
    }
    let none = Accessibility::default();
    PENDING.with_borrow_mut(|pending| {
        pending.clear();
        for (id, (kind, props, pressable)) in drafts {
            let role = role_for(
                props.map_or(&none, |p| &p.accessibility),
                kind,
                pressable || props.is_some_and(|p| p.window_control.is_some()),
            );
            if role != Gtk::Generic {
                pending.insert(id, role);
            }
        }
    });
}

/// A view was created: gives it the role [`prepare`] found and refreshes
/// controllers already targeting its id (recreated under the same `NodeId`).
pub(crate) fn created(surface: &Surface, view: &NshView) {
    let id = view.id();
    if let Some(role) = PENDING.with_borrow_mut(|p| p.remove(&id)) {
        view.set_accessible_role(role);
    }
    if view.kind() == ViewKind::Modal {
        view.update_property(&[accessible::Property::Modal(true)]);
    }
    let mut rel = surface.relations.borrow_mut();
    if !rel.controllers.is_empty() || !rel.active_descendant.is_empty() {
        rel.rebound.insert(id);
    }
}

/// The view's props changed.
pub(crate) fn props_changed(surface: &Rc<Surface>, view: &NshView) {
    // Read before borrowing the state mutably: `id()` borrows it too.
    let id = view.id();
    let test_id = {
        let mut s = view.state_mut();
        let s = &mut *s;
        let mut rel = surface.relations.borrow_mut();
        let controls = &s.props.accessibility.controls;
        if s.access.controls != *controls {
            s.access.controls.clone_from(controls);
            if !controls.is_empty() {
                rel.controllers.insert(id);
                rel.changed.insert(id);
            } else if rel.controllers.remove(&id) {
                rel.changed.insert(id);
            }
        }
        let active_target = s.props.accessibility.active_descendant;
        if (active_target.is_some() || !rel.active_descendant.is_empty())
            && rel.active_descendant.get(&id).copied() != active_target
        {
            match active_target {
                Some(target) => {
                    rel.active_descendant.insert(id, target);
                }
                None => {
                    rel.active_descendant.remove(&id);
                }
            }
            rel.active_changed.insert(id);
        }
        let was_hidden = s
            .access
            .spec
            .as_deref()
            .is_some_and(|spec| spec.flag(FLAG_HIDDEN));
        let is_hidden = s.props.accessibility.hidden || s.style.hidden;
        if (was_hidden != is_hidden || s.access.accessible != s.props.accessibility.accessible)
            && (!rel.controllers.is_empty() || !rel.active_descendant.is_empty())
        {
            rel.refresh_all = true;
        }
        s.access.accessible = s.props.accessibility.accessible;
        let test_id = &s.props.test_id;
        (*test_id != s.access.test_id).then(|| test_id.clone())
    };
    if let Some(id) = test_id {
        // The type name is what GTK shows for unnamed widgets.
        view.set_widget_name(id.as_deref().unwrap_or("NshView"));
        view.state_mut().access.test_id = id;
    }
    events_changed(surface, view);
}

/// The view's event listeners or actions changed: views with press handlers,
/// window controls, or `accessibilityActions` expose an `nsh` action group.
pub(crate) fn events_changed(surface: &Rc<Surface>, view: &NshView) {
    enum ActionUpdate {
        None,
        Install { has_actions: bool },
        Sync(ActivationGroup),
    }

    let action = {
        let s = view.state();
        let has_actions = !s.props.accessibility.actions.is_empty();
        match &s.access.activation {
            Some(group) => {
                if has_actions || group.has_custom() {
                    ActionUpdate::Sync(group.clone())
                } else {
                    ActionUpdate::None
                }
            }
            None if has_actions
                || s.events.contains(EventKind::Press)
                || s.props.window_control.is_some() =>
            {
                ActionUpdate::Install { has_actions }
            }
            None => ActionUpdate::None,
        }
    };
    match action {
        ActionUpdate::None => {}
        ActionUpdate::Install { has_actions } => {
            let group = ActivationGroup::new(surface, view);
            if has_actions {
                group.init_custom(surface, view);
            }
            view.insert_action_group("nsh", Some(&group));
            view.state_mut().access.activation = Some(group);
        }
        ActionUpdate::Sync(group) => group.sync(surface, view),
    }
    update(view);
}

fn is_interactable(surface: &Surface, view: &NshView) -> bool {
    is_interactable_inner(surface, view, true)
}

fn is_interactable_inner(surface: &Surface, view: &NshView, require_mounter: bool) -> bool {
    let Ok(state) = view.try_state() else {
        return false;
    };
    let live_in_mounter = match surface.mounter.try_borrow() {
        Ok(mounter) => mounter.views.get(&state.id) == Some(view),
        Err(_) if !require_mounter => view.parent().is_some() || state.id == nsh_core::ROOT_ID,
        Err(_) => false,
    };
    let a = &state.props.accessibility;
    if a.state.disabled
        || a.accessible == Some(false)
        || !view.is_sensitive()
        || !view.is_mapped()
        || !live_in_mounter
    {
        return false;
    }
    drop(state);
    if crate::system::blocks_activation(view)
        || !crate::navigation::in_focus_scope(surface, view)
        || crate::window::blocked_by_modal(surface, view)
    {
        return false;
    }
    let mut at = Some(view.clone());
    while let Some(view) = at {
        {
            let Ok(s) = view.try_state() else {
                return false;
            };
            if !view.can_target()
                || !view.is_visible()
                || s.style.hidden
                || s.props.accessibility.hidden
                || s.live.as_ref().is_some_and(|live| live.dying())
            {
                return false;
            }
        }
        at = view.parent_view();
    }
    true
}

fn can_activate(surface: &Surface, view: &NshView) -> bool {
    let has_press_or_control = view.try_state().is_ok_and(|state| {
        state.events.contains(EventKind::Press) || state.props.window_control.is_some()
    });
    has_press_or_control && is_interactable(surface, view)
}

fn activate(surface: &Rc<Surface>, view: &NshView) {
    if !can_activate(surface, view) {
        return;
    }
    let control = view.state().props.window_control;
    if let Some(control) = control {
        let Some(window) = view.root().and_downcast::<gtk::Window>() else {
            return;
        };
        let window = window.downgrade();
        let weak_view = view.downgrade();
        let weak_surface = Rc::downgrade(surface);
        // Closing a window may dispose this action while GTK is dispatching it.
        gtk::glib::idle_add_local_once(move || {
            let (Some(surface), Some(view), Some(window)) = (
                weak_surface.upgrade(),
                weak_view.upgrade(),
                window.upgrade(),
            ) else {
                return;
            };
            if can_activate(&surface, &view)
                && view.state().props.window_control == Some(control)
                && view.root().as_ref() == Some(window.upcast_ref())
            {
                crate::window::control(&surface, &window, control);
            }
        });
    } else {
        crate::input::activate(surface, view);
    }
}

/// The view's style changed: `visibility` hides or shows its subtree.
pub(crate) fn style_changed(surface: &Surface, view: &NshView, old: &ViewStyle) {
    if view.state().style.hidden != old.hidden {
        update(view);
        tree_changed(surface);
    }
}

/// A text view's text changed.
pub(crate) fn text_changed(view: &NshView) {
    let first = {
        let mut s = view.state_mut();
        let s = &mut *s;
        let Some(drawn) = &s.text else { return };
        let old = s.access.text.replace(drawn.text.clone());
        match old {
            Some(old)
                if Arc::ptr_eq(&old, &drawn.text)
                    || old.visible_text() == drawn.text.visible_text() =>
            {
                return;
            }
            old => old.is_none(),
        }
    };
    if update(view) && !first {
        announce_live(view);
    }
}

/// Moves the screen reader's focus to `view` (`setAccessibilityFocus`).
/// An input, or a view that has the keyboard focus or may take it now,
/// takes the keyboard focus, which GTK reports to assistive technologies.
/// Any other one (a text, a heading, a view around an input) leaves the
/// keyboard focus where it is (GTK's `grab_focus` would hand it to a
/// focusable view inside): from GTK 4.18 on it is reported focused to
/// assistive technologies alone, AT-SPI's `focused` state and event, as
/// VoiceOver's focus moves on macOS, until the keyboard focus moves
/// ([`clear_reader_focus`]) or another view gets the screen reader's
/// focus; before 4.18, which has no way to say so, it is read out.
pub(crate) fn focus(surface: &Surface, view: &NshView) {
    clear_reader_focus(surface);
    if view.kind() == ViewKind::Input {
        crate::text_input::focus(view);
        return;
    }
    if view.is_focusable() && view.grab_focus() {
        return;
    }
    let Some(changed) = platform_state_changed() else {
        let text = reading(view);
        if !text.is_empty() {
            announce(view, &text);
        }
        return;
    };
    view.set_reader_focus(true);
    surface.reader_focus.borrow().set(Some(view));
    changed(view, gtk::AccessiblePlatformState::Focusable);
    changed(view, gtk::AccessiblePlatformState::Focused);
}

/// Takes the screen reader's focus off the view [`focus`] gave it to: the
/// keyboard focus moved, which assistive technologies follow.
pub(crate) fn clear_reader_focus(surface: &Surface) {
    let view = surface.reader_focus.borrow().upgrade();
    surface.reader_focus.borrow().set(None);
    if let Some(view) = view
        && view.set_reader_focus(false)
        && let Some(changed) = platform_state_changed()
    {
        changed(&view, gtk::AccessiblePlatformState::Focused);
        changed(&view, gtk::AccessiblePlatformState::Focusable);
    }
}

/// Tells assistive technologies that a platform state of a view changed
/// (`gtk_accessible_update_platform_state`), where the GTK the app runs on
/// has it: GTK 4.18 and later. NSH builds against GTK 4.14, so the
/// function is looked up in the process.
fn platform_state_changed() -> Option<fn(&NshView, gtk::AccessiblePlatformState)> {
    use std::{cell::OnceCell, ffi::c_void};

    type Update =
        unsafe extern "C" fn(*mut gtk::ffi::GtkAccessible, gtk::ffi::GtkAccessiblePlatformState);

    #[link(name = "dl")]
    unsafe extern "C" {
        fn dlsym(handle: *mut c_void, symbol: *const std::ffi::c_char) -> *mut c_void;
    }

    thread_local! {
        static UPDATE: OnceCell<Option<Update>> = const { OnceCell::new() };
    }

    fn update() -> Option<Update> {
        UPDATE.with(|u| {
            *u.get_or_init(|| {
                // SAFETY: a lookup in the libraries the process has loaded
                // (a null handle is glibc's `RTLD_DEFAULT`); the symbol is
                // GTK's function of that signature where it exists.
                unsafe {
                    let p = dlsym(
                        std::ptr::null_mut(),
                        c"gtk_accessible_update_platform_state".as_ptr(),
                    );
                    (!p.is_null()).then(|| std::mem::transmute::<*mut c_void, Update>(p))
                }
            })
        })
    }

    fn changed(view: &NshView, state: gtk::AccessiblePlatformState) {
        use gtk::glib::translate::{IntoGlib, ToGlibPtr};
        if let Some(update) = update() {
            // SAFETY: GTK's function, given a live accessible and a state
            // of its enum.
            unsafe {
                update(
                    view.upcast_ref::<gtk::Accessible>().to_glib_none().0,
                    state.into_glib(),
                )
            };
        }
    }

    update().map(|_| changed as fn(&NshView, gtk::AccessiblePlatformState))
}

/// What a screen reader reads of `view`: its label (a text's text), else
/// the labels of the views inside it, in order.
pub(crate) fn reading(view: &NshView) -> String {
    let label = match view.state().access.spec.as_deref() {
        Some(spec) if spec.flag(FLAG_HIDDEN) => return String::new(),
        Some(spec) => spec.label.clone(),
        None => None,
    };
    if let Some(label) = label {
        return label;
    }
    let mut parts = Vec::new();
    let mut child = view.first_child();
    while let Some(c) = child {
        if let Some(v) = c.downcast_ref::<NshView>() {
            let text = reading(v);
            if !text.is_empty() {
                parts.push(text);
            }
        }
        child = c.next_sibling();
    }
    parts.join(" ")
}

/// Has assistive technologies read `text` (`announce`).
pub(crate) fn announce(widget: &impl IsA<gtk::Accessible>, text: &str) {
    widget.announce(
        &crate::text::sanitize_nul(text),
        gtk::AccessibleAnnouncementPriority::Medium,
    );
}

/// Brings what GTK knows of the view up to date; true if its label
/// changed.
fn update(view: &NshView) -> bool {
    let (spec, old, live) = {
        let mut s = view.state_mut();
        let s = &mut *s;
        let a = &s.props.accessibility;
        // An app-drawn window button is a button, as the system's is.
        let pressable = has_press_role(s.events) || s.props.window_control.is_some();
        // Hidden runs are not read.
        let text = s.text.as_ref().map(|t| t.text.visible_text());
        let mut spec = spec_for(a, s.kind, pressable, text.as_deref(), s.style.hidden);
        spec.list_place = s.props.list_place;
        if s.access.spec.as_deref() == Some(&spec) {
            return false;
        }
        (spec, s.access.spec.take(), a.live_region)
    };
    let old = old.as_deref();
    if spec.role != view.accessible_role() {
        set_role(view, spec.role);
    }
    if view.kind() == ViewKind::Input {
        // Assistive technologies read and focus the text box in it; the
        // view only hides that.
        apply(
            view.upcast_ref(),
            old.map(host_spec).as_ref(),
            &host_spec(&spec),
        );
        if let Some(text_box) = crate::text_input::text_box(view) {
            apply(text_box.upcast_ref(), old, &spec);
        }
    } else {
        apply(view.upcast_ref(), old, &spec);
    }
    let label_changed = old.is_some_and(|o| o.label != spec.label);
    let is_text = view.state().text.is_some();
    if label_changed
        && live != LiveRegion::None
        && !is_text
        && let Some(label) = &spec.label
    {
        view.announce(label, priority(live));
    }
    view.state_mut().access.spec = Some(Box::new(spec));
    label_changed
}

/// What an input's view keeps of `spec`: its role and whether it is
/// hidden; the rest is on its text box.
fn host_spec(spec: &Spec) -> Spec {
    Spec {
        role: spec.role,
        label: None,
        description: None,
        range: None,
        checked: None,
        level: None,
        list_place: 0,
        orientation: None,
        expanded: None,
        flags: spec.flags & FLAG_HIDDEN,
    }
}

/// An input's editor was replaced, and with it its text box: gives the new
/// one everything the old one had.
pub(crate) fn editor_replaced(surface: &Surface, view: &NshView, text_box: &gtk::Widget) {
    let spec = view.state().access.spec.clone();
    if let Some(spec) = spec {
        apply(text_box.upcast_ref(), None, &spec);
    }
    // GTK exposes an input through its text box, as source or target.
    let id = view.id();
    let mut rel = surface.relations.borrow_mut();
    if rel.controllers.contains(&id) {
        rel.changed.insert(id);
    }
    if rel.active_descendant.contains_key(&id) {
        rel.active_changed.insert(id);
    }
    if !rel.controllers.is_empty() || !rel.active_descendant.is_empty() {
        rel.rebound.insert(id);
    }
}

/// Changes the role of a view that has one already.
///
/// GTK refuses (with a critical) to change the role of a widget whose AT
/// context is realized, and nothing tells whether it is; taking the view
/// out of the window unrealizes it. Roles rarely change after a view is
/// made ([`prepare`] gives the first one), so the view is detached and
/// put back in its place.
fn set_role(view: &NshView, role: Gtk) {
    match view.parent() {
        Some(parent) if view.root().is_some() => {
            let next = view.next_sibling();
            view.unparent();
            view.set_accessible_role(role);
            view.insert_before(&parent, next.as_ref());
        }
        _ => view.set_accessible_role(role),
    }
}

/// Views with press handlers are buttons.
fn has_press_role(events: EventMask) -> bool {
    events.contains(EventKind::Press) || events.contains(EventKind::LongPress)
}

/// Sets on GTK what differs between `old` and `new`.
fn apply(view: &gtk::Accessible, old: Option<&Spec>, new: &Spec) {
    let mut props: Vec<accessible::Property<'_>> = Vec::new();
    let mut reset: Vec<gtk::AccessibleProperty> = Vec::new();
    push_text(
        &mut props,
        &mut reset,
        old.map(|o| o.label.as_deref()),
        new.label.as_deref(),
        accessible::Property::Label,
        gtk::AccessibleProperty::Label,
    );
    push_text(
        &mut props,
        &mut reset,
        old.map(|o| o.description.as_deref()),
        new.description.as_deref(),
        accessible::Property::Description,
        gtk::AccessibleProperty::Description,
    );
    let old_range = old.map(|o| o.range.as_ref());
    if old_range != Some(new.range.as_ref()) {
        let r = new.range.as_ref();
        let was = old_range.flatten();
        for (now, before, make, key) in [
            (
                r.and_then(|r| r.min),
                was.and_then(|r| r.min),
                accessible::Property::ValueMin as fn(f64) -> accessible::Property<'static>,
                gtk::AccessibleProperty::ValueMin,
            ),
            (
                r.and_then(|r| r.max),
                was.and_then(|r| r.max),
                accessible::Property::ValueMax,
                gtk::AccessibleProperty::ValueMax,
            ),
            (
                r.and_then(|r| r.now),
                was.and_then(|r| r.now),
                accessible::Property::ValueNow,
                gtk::AccessibleProperty::ValueNow,
            ),
        ] {
            match now {
                Some(v) => props.push(make(v as f64)),
                None if before.is_some() => reset.push(key),
                None => {}
            }
        }
        push_text(
            &mut props,
            &mut reset,
            old_range.map(|r| r.and_then(|r| r.text.as_deref())),
            r.and_then(|r| r.text.as_deref()),
            accessible::Property::ValueText,
            gtk::AccessibleProperty::ValueText,
        );
    }
    if old.is_none_or(|o| o.level != new.level) {
        match new.level {
            Some(l) => props.push(accessible::Property::Level(l.min(i32::MAX as u32) as i32)),
            None if old.is_some_and(|o| o.level.is_some()) => {
                reset.push(gtk::AccessibleProperty::Level)
            }
            None => {}
        }
    }
    if old.map_or(0, |o| o.list_place) != new.list_place {
        // Orca takes the size from the item or from what it is in.
        let place = new.list_place.min(i32::MAX as u32) as i32;
        let (relation, key) = if new.role == Gtk::ListItem {
            (
                accessible::Relation::PosInSet(place),
                gtk::AccessibleRelation::PosInSet,
            )
        } else {
            (
                accessible::Relation::SetSize(place),
                gtk::AccessibleRelation::SetSize,
            )
        };
        if place > 0 {
            view.update_relation(&[relation]);
        } else {
            view.reset_relation(key);
        }
    }
    let changed_flags = old.map_or(0, |o| o.flags) ^ new.flags;
    if changed_flags & FLAG_HAS_POPUP != 0 {
        if new.flag(FLAG_HAS_POPUP) {
            props.push(accessible::Property::HasPopup(true));
        } else {
            reset.push(gtk::AccessibleProperty::HasPopup);
        }
    }
    if changed_flags & FLAG_REQUIRED != 0 {
        if new.flag(FLAG_REQUIRED) {
            props.push(accessible::Property::Required(true));
        } else {
            reset.push(gtk::AccessibleProperty::Required);
        }
    }
    if old.and_then(|o| o.orientation) != new.orientation {
        match new.orientation {
            Some(axis) => props.push(accessible::Property::Orientation(match axis {
                nsh_core::geometry::Axis::Horizontal => gtk::Orientation::Horizontal,
                nsh_core::geometry::Axis::Vertical => gtk::Orientation::Vertical,
            })),
            None => reset.push(gtk::AccessibleProperty::Orientation),
        }
    }
    if !props.is_empty() {
        view.update_property(&props);
    }
    for p in reset {
        view.reset_property(p);
    }

    let mut states: Vec<accessible::State> = Vec::new();
    let mut reset: Vec<gtk::AccessibleState> = Vec::new();
    if changed_flags & STATE_FLAGS != 0 {
        for (bit, state, key) in [
            (
                FLAG_DISABLED,
                accessible::State::Disabled(true),
                gtk::AccessibleState::Disabled,
            ),
            (
                FLAG_SELECTED,
                accessible::State::Selected(Some(true)),
                gtk::AccessibleState::Selected,
            ),
            (
                FLAG_BUSY,
                accessible::State::Busy(true),
                gtk::AccessibleState::Busy,
            ),
            (
                FLAG_INVALID,
                accessible::State::Invalid(gtk::AccessibleInvalidState::True),
                gtk::AccessibleState::Invalid,
            ),
            (
                FLAG_HIDDEN,
                accessible::State::Hidden(true),
                gtk::AccessibleState::Hidden,
            ),
        ] {
            if changed_flags & bit == 0 {
                continue;
            }
            if new.flag(bit) {
                states.push(state);
            } else {
                reset.push(key);
            }
        }
    }
    if old.is_none_or(|o| o.expanded != new.expanded) {
        match new.expanded {
            Some(e) => states.push(accessible::State::Expanded(Some(e))),
            None if old.is_some() => reset.push(gtk::AccessibleState::Expanded),
            None => {}
        }
    }
    if old.is_none_or(|o| o.checked != new.checked || o.role != new.role) {
        let key = |role| {
            if role == Gtk::Button {
                gtk::AccessibleState::Pressed
            } else {
                gtk::AccessibleState::Checked
            }
        };
        if let Some(o) = old.filter(|o| o.checked.is_some())
            && (new.checked.is_none() || key(o.role) != key(new.role))
        {
            reset.push(key(o.role));
        }
        if let Some(c) = new.checked {
            let t = match c {
                Checked::False => gtk::AccessibleTristate::False,
                Checked::True => gtk::AccessibleTristate::True,
                Checked::Mixed => gtk::AccessibleTristate::Mixed,
            };
            states.push(if new.role == Gtk::Button {
                accessible::State::Pressed(t)
            } else {
                accessible::State::Checked(t)
            });
        }
    }
    for s in reset {
        view.reset_state(s);
    }
    if !states.is_empty() {
        view.update_state(&states);
    }
}

/// Queues a string property: set when it has a value, reset when it lost
/// one, nothing when it did not change.
fn push_text<'a>(
    props: &mut Vec<accessible::Property<'a>>,
    reset: &mut Vec<gtk::AccessibleProperty>,
    was: Option<Option<&str>>,
    now: Option<&'a str>,
    make: fn(&'a str) -> accessible::Property<'a>,
    key: gtk::AccessibleProperty,
) {
    if was == Some(now) {
        return;
    }
    match now {
        Some(v) => props.push(make(v)),
        None if was.is_some() => reset.push(key),
        None => {}
    }
}

/// What to give GTK for a view of `kind` with accessibility `a`;
/// `invisible` for `visibility: hidden`, which hides the subtree as
/// `accessibilityElementsHidden` does: what is not drawn is not read either.
fn spec_for(
    a: &Accessibility,
    kind: ViewKind,
    pressable: bool,
    text: Option<&str>,
    invisible: bool,
) -> Spec {
    let role = role_for(a, kind, pressable);
    let label = a
        .label
        .as_deref()
        .or(text)
        .map(|s| crate::text::sanitize_nul(s).into_owned());
    let ranged = is_range(role);
    let value = a.value.as_ref();
    // Outside range roles, a value is only read as part of the
    // description; an editor's document value (`text_selection.is_some()`)
    // is excluded so the full document is not dumped into GTK's description.
    let value_text = value
        .filter(|v| v.text_selection.is_none())
        .and_then(|v| v.text.as_deref())
        .filter(|_| !ranged);
    let description = a
        .help_text(value_text)
        .map(|s| match crate::text::sanitize_nul(&s) {
            std::borrow::Cow::Borrowed(_) => s,
            std::borrow::Cow::Owned(clean) => clean,
        });
    Spec {
        role,
        label,
        description,
        range: value.filter(|_| ranged).map(|v| Range {
            min: v.min,
            max: v.max,
            now: v.now,
            text: v.text.as_ref().map(|s| match crate::text::sanitize_nul(s) {
                std::borrow::Cow::Borrowed(_) => s.clone(),
                std::borrow::Cow::Owned(clean) => clean.into(),
            }),
        }),
        checked: match role {
            Gtk::Button => a.state.pressed.or(a.state.checked),
            _ => a.state.checked,
        },
        level: a.level,
        list_place: 0,
        orientation: a.orientation,
        expanded: a.state.expanded,
        flags: (u8::from(a.state.disabled) * FLAG_DISABLED)
            | (u8::from(a.state.selected) * FLAG_SELECTED)
            | (u8::from(a.state.busy) * FLAG_BUSY)
            | (u8::from(a.state.invalid) * FLAG_INVALID)
            | (u8::from(a.hidden || invisible) * FLAG_HIDDEN)
            | (u8::from(a.state.has_popup) * FLAG_HAS_POPUP)
            | (u8::from(a.state.required) * FLAG_REQUIRED),
    }
}

/// The GTK role of a view of `kind`, with press handlers or not.
fn role_for(a: &Accessibility, kind: ViewKind, pressable: bool) -> Gtk {
    match a.role {
        // A widget inside is the text box (`text_input::text_box`).
        Role::None | Role::Textbox if kind == ViewKind::Input => Gtk::Generic,
        Role::None => match kind {
            ViewKind::Text => Gtk::Label,
            ViewKind::Image if a.label.is_some() => Gtk::Img,
            _ if pressable && a.accessible != Some(false) => Gtk::Button,
            // GTK gives generic elements no name: a labelled view is a
            // group, which reads its label.
            _ if a.label.is_some() && a.accessible != Some(false) => Gtk::Group,
            _ => Gtk::Generic,
        },
        Role::Button | Role::ImageButton | Role::KeyboardKey => Gtk::Button,
        Role::Link => Gtk::Link,
        Role::Search => Gtk::SearchBox,
        Role::Textbox => Gtk::TextBox,
        Role::Image => Gtk::Img,
        Role::Text => Gtk::Label,
        Role::Adjustable => Gtk::Slider,
        Role::Header => Gtk::Heading,
        Role::Summary | Role::Status => Gtk::Status,
        Role::Alert => Gtk::Alert,
        Role::Checkbox => Gtk::Checkbox,
        Role::Combobox => Gtk::ComboBox,
        Role::Menu => Gtk::Menu,
        Role::Menubar => Gtk::MenuBar,
        Role::Menuitem | Role::MenuItemCheckbox if a.state.checked.is_some() => {
            Gtk::MenuItemCheckbox
        }
        Role::Menuitem => Gtk::MenuItem,
        Role::MenuItemCheckbox => Gtk::MenuItemCheckbox,
        Role::MenuItemRadio => Gtk::MenuItemRadio,
        Role::Progressbar => Gtk::ProgressBar,
        Role::Radio => Gtk::Radio,
        Role::Radiogroup => Gtk::RadioGroup,
        Role::Scrollbar => Gtk::Scrollbar,
        Role::Spinbutton => Gtk::SpinButton,
        Role::Switch => Gtk::Switch,
        Role::Tab => Gtk::Tab,
        Role::Tablist => Gtk::TabList,
        Role::Timer => Gtk::Timer,
        Role::Toolbar => Gtk::Toolbar,
        Role::List => Gtk::List,
        Role::ListItem => Gtk::ListItem,
        Role::Grid => Gtk::Grid,
        Role::Table => Gtk::Table,
        Role::Row => Gtk::Row,
        Role::Cell => Gtk::Cell,
        Role::ColumnHeader => Gtk::ColumnHeader,
        Role::RowGroup => Gtk::RowGroup,
        Role::Listbox => Gtk::ListBox,
        Role::Option => Gtk::Option,
        Role::Group => Gtk::Group,
        Role::Region => Gtk::Region,
        Role::Navigation => Gtk::Navigation,
        Role::Tree => Gtk::Tree,
        Role::TreeItem => Gtk::TreeItem,
        Role::Dialog => Gtk::Dialog,
        Role::AlertDialog => Gtk::AlertDialog,
        Role::TabPanel => Gtk::TabPanel,
        Role::Splitter => Gtk::Separator,
    }
}

/// Roles whose value is a range (AT-SPI's Value interface).
fn is_range(role: Gtk) -> bool {
    matches!(
        role,
        Gtk::Slider
            | Gtk::ProgressBar
            | Gtk::SpinButton
            | Gtk::Scrollbar
            | Gtk::Meter
            | Gtk::Separator
    )
}

/// How urgently a live region's change is announced.
fn priority(live: LiveRegion) -> gtk::AccessibleAnnouncementPriority {
    match live {
        LiveRegion::Assertive => gtk::AccessibleAnnouncementPriority::High,
        _ => gtk::AccessibleAnnouncementPriority::Medium,
    }
}

/// A text view's text changed: announces it if it is in a live region.
fn announce_live(view: &NshView) {
    let mut at = Some(view.clone());
    while let Some(v) = at {
        let live = v.state().props.accessibility.live_region;
        if live != LiveRegion::None {
            if let Some(t) = &view.state().text {
                view.announce(
                    &crate::text::sanitize_nul(&t.text.visible_text()),
                    priority(live),
                );
            }
            return;
        }
        at = v.parent_view();
    }
}

/// `MountItem::AccessibilityLabel`: the view's label changed, and nothing
/// else. The label is kept in the view's props, so that the next
/// `ViewProps` diffs against it; a label of a live region is announced.
pub(crate) fn label(view: &NshView, label: &Option<Arc<str>>) {
    {
        let mut s = view.state_mut();
        if s.props.accessibility.label == *label {
            return;
        }
        s.props.accessibility.label = label.clone();
    }
    update(view);
}

#[cfg(test)]
mod phase2_tests {
    use nsh_core::{AccessibilityActionDef, EventPayload, InputConfig, PayloadValue};

    use super::*;
    use crate::gtk_test::{apply, flush, run, surface, view, wait_until};

    struct Phase2Window(gtk::Window);

    impl Drop for Phase2Window {
        fn drop(&mut self) {
            self.0.destroy();
        }
    }

    type Recorded = Arc<std::sync::Mutex<Vec<(EventKind, EventPayload)>>>;

    struct Phase2Recorder(Recorded);

    #[nsh_core::element::component]
    fn CustomActionsTarget() -> impl nsh_core::element::IntoElement {
        use nsh_core::prelude::*;

        let events = engine_context::<Phase2Recorder>().unwrap().0.clone();
        let on_action = events.clone();
        let on_press = events.clone();
        let on_fallback_press = events.clone();
        let target = view()
            .test_id("actions-target")
            .label("Actions")
            .w(px(100.0))
            .h(px(40.0))
            .accessibility_actions(vec![
                AccessibilityActionDef {
                    name: "delete".into(),
                    label: Some("Delete".into()),
                },
                AccessibilityActionDef {
                    name: "move_up".into(),
                    label: Some("Move up".into()),
                },
                AccessibilityActionDef {
                    name: "share:link".into(),
                    label: None,
                },
                AccessibilityActionDef {
                    name: "🚀".into(),
                    label: None,
                },
                AccessibilityActionDef {
                    name: "x-custom".into(),
                    label: None,
                },
            ])
            .on(
                EventKind::AccessibilityAction,
                move |payload: &EventPayload| {
                    on_action
                        .lock()
                        .unwrap()
                        .push((EventKind::AccessibilityAction, payload.clone()));
                },
            )
            .on(EventKind::Press, move |payload: &EventPayload| {
                on_press
                    .lock()
                    .unwrap()
                    .push((EventKind::Press, payload.clone()));
            });
        let fallback = view()
            .test_id("fallback-activate")
            .label("Fallback")
            .w(px(100.0))
            .h(px(40.0))
            .accessibility_actions(vec![AccessibilityActionDef {
                name: "activate".into(),
                label: None,
            }])
            .on(EventKind::Press, move |payload: &EventPayload| {
                on_fallback_press
                    .lock()
                    .unwrap()
                    .push((EventKind::Press, payload.clone()));
            });
        view().child(target).child(fallback)
    }

    #[test]
    fn active_descendant_tracks_set_switch_hide_delete_and_recreate() {
        use gtk::glib::translate::from_glib_full;

        run(|| {
            let s = surface();
            for (id, role) in [(2, Role::Listbox), (4, Role::Option), (6, Role::Option)] {
                let mut props = nsh_core::ViewProps::default();
                props.accessibility.role = role;
                apply(
                    &s,
                    &[
                        MountItem::Create {
                            id,
                            kind: ViewKind::View,
                        },
                        MountItem::Insert {
                            parent: nsh_core::ROOT_ID,
                            child: id,
                            before: None,
                        },
                        MountItem::ViewProps {
                            id,
                            props: Box::new(props),
                        },
                    ],
                );
            }

            let has_active = |surface: &Surface| -> bool {
                let views = &surface.mounter.borrow().views;
                let src = views[&2].upcast_ref::<gtk::Accessible>().as_ptr();
                // SAFETY: `src` is a live `GtkAccessible`.
                unsafe {
                    gtk::ffi::gtk_test_accessible_has_relation(
                        src,
                        gtk::ffi::GTK_ACCESSIBLE_RELATION_ACTIVE_DESCENDANT,
                    ) != 0
                }
            };
            let check_active = |surface: &Surface, target: NodeId| -> Option<String> {
                let views = &surface.mounter.borrow().views;
                let src = views[&2].upcast_ref::<gtk::Accessible>().as_ptr();
                let dst = views[&target].upcast_ref::<gtk::Accessible>().as_ptr();
                // SAFETY: `src` and `dst` are live `GtkAccessible` objects.
                unsafe {
                    from_glib_full::<_, Option<gtk::glib::GString>>(
                        gtk::ffi::gtk_test_accessible_check_relation(
                            src,
                            gtk::ffi::GTK_ACCESSIBLE_RELATION_ACTIVE_DESCENDANT,
                            dst,
                        ),
                    )
                    .map(Into::into)
                }
            };

            let set_active = |target: Option<NodeId>| {
                let mut props = nsh_core::ViewProps::default();
                props.accessibility.role = Role::Listbox;
                props.accessibility.active_descendant = target;
                apply(
                    &s,
                    &[MountItem::ViewProps {
                        id: 2,
                        props: Box::new(props),
                    }],
                );
                s.mounter.borrow_mut().end_batch(&s);
            };

            // Initially unset.
            s.mounter.borrow_mut().end_batch(&s);
            assert!(!has_active(&s));

            // Set to option 4, then switch to option 6.
            set_active(Some(4));
            assert!(has_active(&s));
            assert_eq!(check_active(&s, 4), None);

            set_active(Some(6));
            assert_eq!(check_active(&s, 6), None);

            // Hiding target 6 clears the relation; unhiding restores it.
            for (hidden, expect_present) in [(true, false), (false, true)] {
                let mut props = nsh_core::ViewProps::default();
                props.accessibility.role = Role::Option;
                props.accessibility.hidden = hidden;
                apply(
                    &s,
                    &[MountItem::ViewProps {
                        id: 6,
                        props: Box::new(props),
                    }],
                );
                s.mounter.borrow_mut().end_batch(&s);
                assert_eq!(has_active(&s), expect_present);
                if expect_present {
                    assert_eq!(check_active(&s, 6), None);
                }
            }

            // Deleting target 6 resets the relation; recreating under id 6 rebinds it.
            apply(
                &s,
                &[MountItem::Remove { id: 6 }, MountItem::Delete { id: 6 }],
            );
            s.mounter.borrow_mut().end_batch(&s);
            assert!(!has_active(&s));

            let mut props = nsh_core::ViewProps::default();
            props.accessibility.role = Role::Option;
            apply(
                &s,
                &[
                    MountItem::Create {
                        id: 6,
                        kind: ViewKind::View,
                    },
                    MountItem::Insert {
                        parent: nsh_core::ROOT_ID,
                        child: 6,
                        before: None,
                    },
                    MountItem::ViewProps {
                        id: 6,
                        props: Box::new(props),
                    },
                ],
            );
            s.mounter.borrow_mut().end_batch(&s);
            assert!(has_active(&s));
            assert_eq!(check_active(&s, 6), None);

            // Clearing active_descendant resets it; reset() clears relation state cleanly.
            set_active(None);
            assert!(!has_active(&s));
            tree_changed(&s);
            reset(&s);
            assert!(s.relations.borrow().active_descendant.is_empty());
        });
    }

    #[test]
    fn active_descendant_rebinds_across_editor_replaced() {
        use gtk::glib::translate::from_glib_full;

        run(|| {
            let s = surface();
            let mut input_props = nsh_core::ViewProps::default();
            input_props.accessibility.active_descendant = Some(12);
            let mut option_props = nsh_core::ViewProps::default();
            option_props.accessibility.role = Role::Option;
            apply(
                &s,
                &[
                    MountItem::Create {
                        id: 10,
                        kind: ViewKind::Input,
                    },
                    MountItem::Insert {
                        parent: nsh_core::ROOT_ID,
                        child: 10,
                        before: None,
                    },
                    MountItem::ViewProps {
                        id: 10,
                        props: Box::new(input_props),
                    },
                    MountItem::Create {
                        id: 12,
                        kind: ViewKind::Input,
                    },
                    MountItem::Insert {
                        parent: nsh_core::ROOT_ID,
                        child: 12,
                        before: None,
                    },
                    MountItem::ViewProps {
                        id: 12,
                        props: Box::new(option_props),
                    },
                ],
            );
            s.mounter.borrow_mut().end_batch(&s);

            let check_input_rel = || -> Option<String> {
                let views = &s.mounter.borrow().views;
                let src_box = crate::text_input::text_box(&views[&10]).unwrap();
                let dst_box = crate::text_input::text_box(&views[&12]).unwrap();
                let src = src_box.upcast_ref::<gtk::Accessible>().as_ptr();
                let dst = dst_box.upcast_ref::<gtk::Accessible>().as_ptr();
                // SAFETY: `src` and `dst` are live `GtkAccessible` text boxes.
                unsafe {
                    from_glib_full::<_, Option<gtk::glib::GString>>(
                        gtk::ffi::gtk_test_accessible_check_relation(
                            src,
                            gtk::ffi::GTK_ACCESSIBLE_RELATION_ACTIVE_DESCENDANT,
                            dst,
                        ),
                    )
                    .map(Into::into)
                }
            };
            assert_eq!(check_input_rel(), None);

            // Replace source editor (single-line -> multiline).
            let multi = InputConfig {
                multiline: true,
                ..Default::default()
            };
            apply(
                &s,
                &[MountItem::Input {
                    id: 10,
                    config: Box::new(multi.clone()),
                }],
            );
            s.mounter.borrow_mut().end_batch(&s);
            assert!(
                crate::text_input::text_box(&view(&s, 10))
                    .unwrap()
                    .is::<gtk::TextView>()
            );
            assert_eq!(check_input_rel(), None);

            // Replace target editor (single-line -> multiline).
            apply(
                &s,
                &[MountItem::Input {
                    id: 12,
                    config: Box::new(multi),
                }],
            );
            s.mounter.borrow_mut().end_batch(&s);
            assert!(
                crate::text_input::text_box(&view(&s, 12))
                    .unwrap()
                    .is::<gtk::TextView>()
            );
            assert_eq!(check_input_rel(), None);
        });
    }

    #[test]
    fn accessibility_actions_encode_signal_and_dispatch() {
        run(|| {
            let s = surface();
            let recorded = Arc::new(std::sync::Mutex::new(Vec::new()));
            let mut config =
                nsh_engine::EngineConfig::new(nsh_engine::Root::of::<CustomActionsTarget>());
            config.context = config.context.with(Phase2Recorder(recorded.clone()));
            s.start(config);
            let _window = Phase2Window(crate::gtk_test::show(&s));

            let mut target = None;
            assert!(wait_until(|| {
                target = s
                    .mounter
                    .borrow()
                    .views
                    .values()
                    .find(|v| v.state().props.test_id.as_deref() == Some("actions-target"))
                    .filter(|v| v.is_mapped())
                    .cloned();
                target.is_some()
            }));
            let target = target.unwrap();
            let group = target
                .state()
                .access
                .activation
                .clone()
                .expect("activation group attached");

            let listed = group.list_actions();
            assert!(
                listed
                    .iter()
                    .all(|name| gtk::gio::Action::name_is_valid(name))
            );
            assert!(listed.iter().any(|name| name == "activate"));
            assert!(listed.iter().any(|name| name == "delete"));
            let encoded_move = activation_group::gio_action_name("move_up");
            let encoded_colon = activation_group::gio_action_name("share:link");
            let encoded_emoji = activation_group::gio_action_name("🚀");
            let encoded_x = activation_group::gio_action_name("x-custom");
            assert_ne!(encoded_move, "move_up");
            assert_ne!(encoded_x, "x-custom");
            assert!(listed.iter().any(|name| name == &encoded_move));
            assert!(listed.iter().any(|name| name == &encoded_colon));
            assert!(listed.iter().any(|name| name == &encoded_emoji));
            assert!(listed.iter().any(|name| name == &encoded_x));

            // Activating valid and encoded actions preserves exact original actionName.
            for gio_name in [
                "delete",
                encoded_move.as_str(),
                encoded_colon.as_str(),
                encoded_emoji.as_str(),
                encoded_x.as_str(),
            ] {
                assert!(group.has_action(gio_name));
                assert!(group.is_action_enabled(gio_name));
                target
                    .activate_action(&format!("nsh.{gio_name}"), None)
                    .unwrap();
            }
            flush(&s);
            assert_eq!(
                *recorded.lock().unwrap(),
                vec![
                    (
                        EventKind::AccessibilityAction,
                        EventPayload::Map(vec![("actionName", PayloadValue::Str("delete".into()))])
                    ),
                    (
                        EventKind::AccessibilityAction,
                        EventPayload::Map(vec![(
                            "actionName",
                            PayloadValue::Str("move_up".into())
                        )])
                    ),
                    (
                        EventKind::AccessibilityAction,
                        EventPayload::Map(vec![(
                            "actionName",
                            PayloadValue::Str("share:link".into())
                        )])
                    ),
                    (
                        EventKind::AccessibilityAction,
                        EventPayload::Map(vec![("actionName", PayloadValue::Str("🚀".into()))])
                    ),
                    (
                        EventKind::AccessibilityAction,
                        EventPayload::Map(vec![(
                            "actionName",
                            PayloadValue::Str("x-custom".into())
                        )])
                    ),
                ]
            );
            recorded.lock().unwrap().clear();

            // Without custom "activate" in actions, nsh.activate preserves Press behavior.
            target.activate_action("nsh.activate", None).unwrap();
            flush(&s);
            assert_eq!(
                *recorded.lock().unwrap(),
                vec![(EventKind::Press, EventPayload::None)]
            );
            recorded.lock().unwrap().clear();

            // Dynamic action_added / action_removed / action_enabled_changed signals.
            let added = Rc::new(RefCell::new(Vec::<String>::new()));
            let removed = Rc::new(RefCell::new(Vec::<String>::new()));
            let toggled = Rc::new(RefCell::new(Vec::<(String, bool)>::new()));
            let a = added.clone();
            group.connect_action_added(None, move |_, name| a.borrow_mut().push(name.to_owned()));
            let r = removed.clone();
            group.connect_action_removed(None, move |_, name| r.borrow_mut().push(name.to_owned()));
            let t = toggled.clone();
            group.connect_action_enabled_changed(None, move |_, name, on| {
                t.borrow_mut().push((name.to_owned(), on))
            });

            let mut props = target.state().props.clone();
            props.accessibility.actions = vec![
                AccessibilityActionDef {
                    name: "activate".into(),
                    label: None,
                },
                AccessibilityActionDef {
                    name: "archive".into(),
                    label: Some("Archive".into()),
                },
            ];
            apply(
                &s,
                &[MountItem::ViewProps {
                    id: target.id(),
                    props: props.clone(),
                }],
            );
            assert!(added.borrow().contains(&"archive".to_owned()));
            assert!(removed.borrow().contains(&"delete".to_owned()));
            assert!(removed.borrow().contains(&encoded_move));
            // Custom "activate" routes through EventKind::AccessibilityAction.
            target.activate_action("nsh.activate", None).unwrap();
            flush(&s);
            assert_eq!(
                *recorded.lock().unwrap(),
                vec![(
                    EventKind::AccessibilityAction,
                    EventPayload::Map(vec![("actionName", PayloadValue::Str("activate".into()))])
                )]
            );
            recorded.lock().unwrap().clear();

            // Disabling emits action_enabled_changed and blocks execution.
            props.accessibility.state.disabled = true;
            apply(
                &s,
                &[MountItem::ViewProps {
                    id: target.id(),
                    props: props.clone(),
                }],
            );
            assert!(toggled.borrow().contains(&("archive".to_owned(), false)));
            assert!(toggled.borrow().contains(&("activate".to_owned(), false)));
            target.activate_action("nsh.archive", None).unwrap();
            flush(&s);
            assert!(recorded.lock().unwrap().is_empty());

            props.accessibility.state.disabled = false;
            apply(
                &s,
                &[MountItem::ViewProps {
                    id: target.id(),
                    props,
                }],
            );
            assert!(toggled.borrow().contains(&("archive".to_owned(), true)));

            // Custom-actions-only view (without Press) excludes "activate" from list_actions
            // while keeping has_action("activate") true and disabled.
            let mut action_only_props = nsh_core::ViewProps::default();
            action_only_props.accessibility.actions = vec![AccessibilityActionDef {
                name: "dismiss".into(),
                label: Some("Dismiss".into()),
            }];
            let mut action_events = EventMask::default();
            action_events.set(EventKind::AccessibilityAction, true);
            apply(
                &s,
                &[
                    MountItem::Create {
                        id: 910,
                        kind: ViewKind::View,
                    },
                    MountItem::ViewProps {
                        id: 910,
                        props: Box::new(action_only_props),
                    },
                    MountItem::Events {
                        id: 910,
                        events: action_events,
                    },
                    MountItem::Insert {
                        parent: nsh_core::ROOT_ID,
                        child: 910,
                        before: None,
                    },
                ],
            );
            let only = view(&s, 910);
            assert!(wait_until(|| only.is_mapped()));
            let only_group = only.state().access.activation.clone().unwrap();
            assert_eq!(only_group.list_actions(), ["dismiss"]);
            assert!(only_group.has_action("activate"));
            assert!(!only_group.is_action_enabled("activate"));
            assert!(only_group.is_action_enabled("dismiss"));
            // Removing EventKind::AccessibilityAction emits action_enabled_changed("dismiss", false)
            // because mapping already synced the cached enabled state to true.
            let only_toggled = Rc::new(RefCell::new(Vec::<(String, bool)>::new()));
            let ot = only_toggled.clone();
            only_group.connect_action_enabled_changed(None, move |_, name, on| {
                ot.borrow_mut().push((name.to_owned(), on));
            });
            apply(
                &s,
                &[MountItem::Events {
                    id: 910,
                    events: EventMask::default(),
                }],
            );
            assert!(!only_group.is_action_enabled("dismiss"));
            assert_eq!(*only_toggled.borrow(), vec![("dismiss".to_owned(), false)]);

            // Duplicate, empty, and NUL action names deduplicate and preserve exact payload.
            let encoded_empty = activation_group::gio_action_name("");
            let encoded_nul = activation_group::gio_action_name("a\0b");
            assert!(gtk::gio::Action::name_is_valid(&encoded_empty));
            assert!(gtk::gio::Action::name_is_valid(&encoded_nul));
            let mut edge_props = target.state().props.clone();
            edge_props.accessibility.actions = vec![
                AccessibilityActionDef {
                    name: "dup".into(),
                    label: None,
                },
                AccessibilityActionDef {
                    name: "dup".into(),
                    label: Some("Second".into()),
                },
                AccessibilityActionDef {
                    name: "".into(),
                    label: None,
                },
                AccessibilityActionDef {
                    name: "a\0b".into(),
                    label: None,
                },
            ];
            apply(
                &s,
                &[MountItem::ViewProps {
                    id: target.id(),
                    props: edge_props,
                }],
            );
            let edge_listed = group.list_actions();
            assert_eq!(edge_listed.iter().filter(|n| *n == "dup").count(), 1);
            assert!(edge_listed.iter().any(|n| n == &encoded_empty));
            assert!(edge_listed.iter().any(|n| n == &encoded_nul));
            recorded.lock().unwrap().clear();
            target
                .activate_action(&format!("nsh.{encoded_empty}"), None)
                .unwrap();
            target
                .activate_action(&format!("nsh.{encoded_nul}"), None)
                .unwrap();
            flush(&s);
            assert_eq!(
                *recorded.lock().unwrap(),
                vec![
                    (
                        EventKind::AccessibilityAction,
                        EventPayload::Map(vec![("actionName", PayloadValue::Str(String::new()))])
                    ),
                    (
                        EventKind::AccessibilityAction,
                        EventPayload::Map(vec![("actionName", PayloadValue::Str("a\0b".into()))])
                    ),
                ]
            );

            // View with Press + custom "activate" WITHOUT AccessibilityAction listener
            // falls back to Press activation.
            let fallback_view = s
                .mounter
                .borrow()
                .views
                .values()
                .find(|v| v.state().props.test_id.as_deref() == Some("fallback-activate"))
                .cloned()
                .unwrap();
            assert!(wait_until(|| fallback_view.is_mapped()));
            let fallback_group = fallback_view.state().access.activation.clone().unwrap();
            assert!(fallback_group.is_action_enabled("activate"));
            recorded.lock().unwrap().clear();
            fallback_view.activate_action("nsh.activate", None).unwrap();
            flush(&s);
            assert_eq!(
                *recorded.lock().unwrap(),
                vec![(EventKind::Press, EventPayload::None)]
            );

            // LongPress / PressDown only views without accessibilityActions keep activation None.
            for (id, event) in [(911, EventKind::LongPress), (912, EventKind::PressDown)] {
                let mut events = EventMask::default();
                events.set(event, true);
                apply(
                    &s,
                    &[
                        MountItem::Create {
                            id,
                            kind: ViewKind::View,
                        },
                        MountItem::Events { id, events },
                    ],
                );
                assert!(view(&s, id).state().access.activation.is_none());
            }

            // Plain pressable view stays off the custom-action path until actions are added,
            // and returns to it once actions are cleared.
            let mut press_events = EventMask::default();
            press_events.set(EventKind::Press, true);
            press_events.set(EventKind::AccessibilityAction, true);
            apply(
                &s,
                &[
                    MountItem::Create {
                        id: 913,
                        kind: ViewKind::View,
                    },
                    MountItem::Events {
                        id: 913,
                        events: press_events,
                    },
                    MountItem::Insert {
                        parent: nsh_core::ROOT_ID,
                        child: 913,
                        before: None,
                    },
                ],
            );
            let plain = view(&s, 913);
            assert!(wait_until(|| plain.is_mapped()));
            let plain_group = plain.state().access.activation.clone().unwrap();
            assert!(!plain_group.has_custom());
            assert_eq!(plain_group.list_actions(), ["activate"]);
            let plain_added = Rc::new(RefCell::new(Vec::<String>::new()));
            let plain_removed = Rc::new(RefCell::new(Vec::<String>::new()));
            let pa = plain_added.clone();
            plain_group.connect_action_added(None, move |_, name| {
                pa.borrow_mut().push(name.to_owned());
            });
            let pr = plain_removed.clone();
            plain_group.connect_action_removed(None, move |_, name| {
                pr.borrow_mut().push(name.to_owned());
            });

            let mut label_props = nsh_core::ViewProps::default();
            label_props.accessibility.label = Some("Save".into());
            apply(
                &s,
                &[MountItem::ViewProps {
                    id: 913,
                    props: Box::new(label_props.clone()),
                }],
            );
            assert!(!plain_group.has_custom());

            label_props.accessibility.actions = vec![AccessibilityActionDef {
                name: "pin".into(),
                label: None,
            }];
            apply(
                &s,
                &[MountItem::ViewProps {
                    id: 913,
                    props: Box::new(label_props.clone()),
                }],
            );
            assert!(plain_group.has_custom());
            assert_eq!(*plain_added.borrow(), vec!["pin".to_owned()]);
            assert_eq!(plain_group.list_actions(), ["activate", "pin"]);

            label_props.accessibility.actions.clear();
            apply(
                &s,
                &[MountItem::ViewProps {
                    id: 913,
                    props: Box::new(label_props),
                }],
            );
            assert!(!plain_group.has_custom());
            assert_eq!(*plain_removed.borrow(), vec!["pin".to_owned()]);
            assert_eq!(plain_group.list_actions(), ["activate"]);
        });
    }
}

#[cfg(test)]
mod tests {
    use nsh_core::{AccessibilityState, AccessibilityValue, EventPayload};

    use super::*;
    use crate::gtk_test::flush;

    #[test]
    fn gtk_controls_names_the_direct_rows() {
        use gtk::glib::translate::from_glib_full;

        use crate::gtk_test::{apply, run, surface};
        run(|| {
            let s = surface();
            for (id, role, controls) in [
                (2, Role::Button, &[4, 6][..]),
                (4, Role::Row, &[6]),
                (6, Role::Row, &[]),
            ] {
                let mut props = nsh_core::ViewProps::default();
                (props.accessibility.role, props.accessibility.controls) =
                    (role, controls.to_vec());
                let mk = MountItem::Create {
                    id,
                    kind: ViewKind::View,
                };
                let ins = MountItem::Insert {
                    parent: nsh_core::ROOT_ID,
                    child: id,
                    before: None,
                };
                apply(
                    &s,
                    &[
                        mk,
                        ins,
                        MountItem::ViewProps {
                            id,
                            props: Box::new(props),
                        },
                    ],
                );
            }
            s.mounter.borrow_mut().end_batch(&s);
            {
                let views = &s.mounter.borrow().views;
                let ptr = |id| views[&id].upcast_ref::<gtk::Accessible>().as_ptr();
                // SAFETY: GTK reads a NULL-terminated list of live GtkAccessible pointers.
                let check = |src: *mut gtk::ffi::GtkAccessible,
                             a: *mut gtk::ffi::GtkAccessible,
                             b: *mut gtk::ffi::GtkAccessible| unsafe {
                    let rel = gtk::ffi::GTK_ACCESSIBLE_RELATION_CONTROLS;
                    let end = std::ptr::null::<gtk::ffi::GtkAccessible>();
                    let res = gtk::ffi::gtk_test_accessible_check_relation(src, rel, a, b, end);
                    from_glib_full::<_, Option<gtk::glib::GString>>(res)
                };
                assert_eq!(check(ptr(2), ptr(4), ptr(6)), None);
                assert_eq!(check(ptr(4), ptr(6), std::ptr::null_mut()), None);
            }

            // Recreating target 4 under the same NodeId refreshes controller 2
            // without a new ViewProps on 2.
            apply(
                &s,
                &[
                    MountItem::Remove { id: 4 },
                    MountItem::Delete { id: 4 },
                    MountItem::Create {
                        id: 4,
                        kind: ViewKind::View,
                    },
                    MountItem::Insert {
                        parent: nsh_core::ROOT_ID,
                        child: 4,
                        before: None,
                    },
                ],
            );
            s.mounter.borrow_mut().end_batch(&s);
            let check_rel = |a: Option<NodeId>, b: Option<NodeId>| {
                let views = &s.mounter.borrow().views;
                let ptr = |id: Option<NodeId>| {
                    id.map_or(std::ptr::null_mut(), |id| {
                        views[&id].upcast_ref::<gtk::Accessible>().as_ptr()
                    })
                };
                // SAFETY: GTK reads a NULL-terminated list of live GtkAccessible pointers.
                unsafe {
                    let rel = gtk::ffi::GTK_ACCESSIBLE_RELATION_CONTROLS;
                    let end = std::ptr::null::<gtk::ffi::GtkAccessible>();
                    from_glib_full::<_, Option<gtk::glib::GString>>(
                        gtk::ffi::gtk_test_accessible_check_relation(
                            ptr(Some(2)),
                            rel,
                            ptr(a),
                            ptr(b),
                            end,
                        ),
                    )
                }
            };
            assert_eq!(check_rel(Some(4), Some(6)), None);

            // Hiding target 4 drops it from controller 2 without a new ViewProps on 2.
            for (hidden, want_a, want_b) in [(true, Some(6), None), (false, Some(4), Some(6))] {
                let mut props = nsh_core::ViewProps::default();
                props.accessibility.role = Role::Row;
                props.accessibility.hidden = hidden;
                apply(
                    &s,
                    &[MountItem::ViewProps {
                        id: 4,
                        props: Box::new(props),
                    }],
                );
                s.mounter.borrow_mut().end_batch(&s);
                assert_eq!(check_rel(want_a, want_b), None);
            }
        });
    }

    #[test]
    fn activation_tracks_current_listeners_and_props() {
        use crate::gtk_test::{apply, run, surface, view};

        run(|| {
            let surface = surface();
            apply(
                &surface,
                &[MountItem::Create {
                    id: 2,
                    kind: ViewKind::View,
                }],
            );
            let button = view(&surface, 2);
            assert!(button.state().access.activation.is_none());
            let mut props = button.state().props.clone();
            props.accessibility.role = Role::Button;
            apply(
                &surface,
                &[MountItem::ViewProps {
                    id: 2,
                    props: props.clone(),
                }],
            );
            let mut events = EventMask::default();
            events.set(EventKind::Press, true);
            apply(&surface, &[MountItem::Events { id: 2, events }]);
            assert!(!button.is_mapped());
            let _window = TestWindow(crate::gtk_test::show(&surface));
            apply(
                &surface,
                &[MountItem::Insert {
                    parent: nsh_core::ROOT_ID,
                    child: 2,
                    before: None,
                }],
            );
            assert!(crate::gtk_test::wait_until(|| button.is_mapped()));
            let action = button.state().access.activation.clone().unwrap();
            assert!(action.is_action_enabled("activate"));
            assert!(action.action_parameter_type("activate").is_none());

            props.accessibility.accessible = Some(false);
            apply(
                &surface,
                &[MountItem::ViewProps {
                    id: 2,
                    props: props.clone(),
                }],
            );
            assert!(!action.is_action_enabled("activate"));
            props.accessibility.accessible = None;
            apply(
                &surface,
                &[MountItem::ViewProps {
                    id: 2,
                    props: props.clone(),
                }],
            );
            assert!(action.is_action_enabled("activate"));
            events.set(EventKind::Press, false);
            events.set(EventKind::LongPress, true);
            apply(&surface, &[MountItem::Events { id: 2, events }]);
            assert!(!action.is_action_enabled("activate"));
            events.set(EventKind::Press, true);
            apply(&surface, &[MountItem::Events { id: 2, events }]);
            assert!(action.is_action_enabled("activate"));

            props.accessibility.state.disabled = true;
            apply(
                &surface,
                &[MountItem::ViewProps {
                    id: 2,
                    props: props.clone(),
                }],
            );
            assert!(!action.is_action_enabled("activate"));
            props.accessibility.state.disabled = false;
            props.accessibility.hidden = true;
            apply(
                &surface,
                &[MountItem::ViewProps {
                    id: 2,
                    props: props.clone(),
                }],
            );
            assert!(!action.is_action_enabled("activate"));
            props.accessibility.hidden = false;
            apply(&surface, &[MountItem::ViewProps { id: 2, props }]);
            assert!(action.is_action_enabled("activate"));
            assert_eq!(button.state().access.activation.as_ref(), Some(&action));

            let mut style = button.state().style.clone();
            style.hidden = true;
            apply(
                &surface,
                &[MountItem::ViewStyle {
                    id: 2,
                    style: style.clone(),
                }],
            );
            assert!(!action.is_action_enabled("activate"));
            style.hidden = false;
            apply(&surface, &[MountItem::ViewStyle { id: 2, style }]);
            assert!(action.is_action_enabled("activate"));

            for (id, kind, event) in [
                (4, ViewKind::View, EventKind::LongPress),
                (5, ViewKind::View, EventKind::PressDown),
            ] {
                let mut events = EventMask::default();
                events.set(event, true);
                apply(
                    &surface,
                    &[
                        MountItem::Create { id, kind },
                        MountItem::Events { id, events },
                    ],
                );
                assert!(view(&surface, id).state().access.activation.is_none());
            }
        });
    }

    type Recorded = Arc<std::sync::Mutex<Vec<(EventKind, EventPayload)>>>;

    struct Recorder(Recorded);

    #[nsh_core::element::component]
    fn Activation() -> impl nsh_core::element::IntoElement {
        use nsh_core::prelude::*;

        recording_target(view())
    }

    #[nsh_core::element::component]
    fn ImageActivation() -> impl nsh_core::element::IntoElement {
        recording_target(nsh_core::element::image(""))
    }

    #[nsh_core::element::component]
    fn TextActivation() -> impl nsh_core::element::IntoElement {
        recording_target(nsh_core::element::text("Press text"))
    }

    #[cfg(feature = "dev")]
    #[nsh_core::element::component]
    fn InputActivation() -> impl nsh_core::element::IntoElement {
        use nsh_core::prelude::*;

        recording_target(nsh_core::element::input().p(px(12.0)))
    }

    #[cfg(feature = "dev")]
    #[nsh_core::element::component]
    fn LabelledInput() -> impl nsh_core::element::IntoElement {
        use nsh_core::prelude::*;

        let email = nsh_core::element::input()
            .test_id("activation")
            .label("Email")
            .hint("Work address")
            .accessibility_state(AccessibilityState {
                invalid: true,
                ..Default::default()
            })
            .w(px(200.0))
            .h(px(40.0));
        let password = nsh_core::element::input()
            .label("Password")
            .default_value("secret")
            .masked(true)
            .w(px(200.0))
            .h(px(40.0));
        view().child(email).child(password)
    }

    /// An input is read as its editor: a text box with the input's name
    /// and states, and no labelled group around it.
    #[test]
    #[cfg(feature = "dev")]
    fn input_reads_as_its_editor() {
        let ran = with_root(nsh_engine::Root::of::<LabelledInput>(), |_, input, _| {
            assert_eq!(input.accessible_role(), Gtk::Generic);
            let editor = crate::text_input::editor(input).unwrap();
            assert!(editor.is::<gtk::Text>());
            assert_eq!(editor.accessible_role(), Gtk::TextBox);
            let spec = input.state().access.spec.clone().unwrap();
            assert_eq!(spec.label.as_deref(), Some("Email"));
            assert!(spec.flag(FLAG_INVALID));
        });
        assert!(ran.is_some(), "the test requires a GTK display");
    }

    #[test]
    #[cfg(feature = "dev")]
    #[ignore = "requires an AT-SPI session bus, Python 3 and libatspi"]
    fn atspi_input_reads_as_a_text_box() {
        let ran = with_root(nsh_engine::Root::of::<LabelledInput>(), |_, input, _| {
            crate::text_input::focus(input);
            let editor = crate::text_input::editor(input).unwrap();
            assert!(crate::gtk_test::wait_until(|| editor.has_focus()));
            let mut client = std::process::Command::new("python3")
                .args(["-I", "-c", include_str!("atspi_input_test.py")])
                .spawn()
                .expect("the AT-SPI client starts");
            let mut status = None;
            assert!(
                crate::gtk_test::wait_until(|| {
                    status = client.try_wait().unwrap();
                    status.is_some()
                }),
                "the AT-SPI client timed out"
            );
            assert!(status.unwrap().success(), "AT-SPI input check failed");
        });
        assert!(ran.is_some(), "the AT-SPI test requires a GTK display");
    }

    fn recording_target(
        target: impl nsh_core::element::Interactive + nsh_core::element::Accessible,
    ) -> impl nsh_core::element::IntoElement {
        use nsh_core::prelude::*;

        let events = engine_context::<Recorder>().unwrap().0.clone();
        let down = events.clone();
        let up = events.clone();
        target
            .test_id("activation")
            .label("Activate")
            .w(px(100.0))
            .h(px(40.0))
            .on(EventKind::PressDown, move |payload: &EventPayload| {
                down.lock()
                    .unwrap()
                    .push((EventKind::PressDown, payload.clone()));
            })
            .on(EventKind::PressUp, move |payload: &EventPayload| {
                up.lock()
                    .unwrap()
                    .push((EventKind::PressUp, payload.clone()));
            })
            .on(EventKind::Press, move |payload: &EventPayload| {
                events
                    .lock()
                    .unwrap()
                    .push((EventKind::Press, payload.clone()));
            })
    }

    fn with_activation(
        check: impl FnOnce(&Rc<Surface>, &NshView, &Recorded) + Send + 'static,
    ) -> Option<()> {
        with_root(nsh_engine::Root::of::<Activation>(), check)
    }

    fn with_root(
        root: nsh_engine::Root,
        check: impl FnOnce(&Rc<Surface>, &NshView, &Recorded) + Send + 'static,
    ) -> Option<()> {
        crate::gtk_test::run(move || {
            let surface = crate::gtk_test::surface();
            let events = Arc::new(std::sync::Mutex::new(Vec::new()));
            let mut config = nsh_engine::EngineConfig::new(root);
            config.context = config.context.with(Recorder(events.clone()));
            surface.start(config);
            let window = TestWindow(crate::gtk_test::show(&surface));
            let mut button = None;
            assert!(crate::gtk_test::wait_until(|| {
                button = surface
                    .mounter
                    .borrow()
                    .views
                    .values()
                    .find(|view| view.state().props.test_id.as_deref() == Some("activation"))
                    .filter(|view| view.is_mapped())
                    .cloned();
                button.is_some()
            }));
            let button = button.unwrap();
            assert!(!button.is_focus());
            check(&surface, &button, &events);
            drop(window);
        })
    }

    struct TestWindow(gtk::Window);

    impl Drop for TestWindow {
        fn drop(&mut self) {
            self.0.destroy();
        }
    }

    fn expected_press() -> [(EventKind, EventPayload); 3] {
        [EventKind::PressDown, EventKind::PressUp, EventKind::Press]
            .map(|kind| (kind, EventPayload::None))
    }

    fn activation_case(activate: impl FnOnce(&NshView) + Send + 'static) -> Option<()> {
        with_activation(move |surface, button, events| {
            activate(button);
            flush(surface);
            assert_eq!(*events.lock().unwrap(), expected_press());
            assert!(!button.is_focus());

            events.lock().unwrap().clear();
            let mut props = surface.root.state().props.clone();
            props.accessibility.hidden = true;
            crate::gtk_test::apply(
                surface,
                &[MountItem::ViewProps {
                    id: nsh_core::ROOT_ID,
                    props: props.clone(),
                }],
            );
            button.activate_action("nsh.activate", None).unwrap();
            flush(surface);
            assert!(
                events.lock().unwrap().is_empty(),
                "a hidden ancestor blocks activation"
            );
            props.accessibility.hidden = false;
            crate::gtk_test::apply(
                surface,
                &[MountItem::ViewProps {
                    id: nsh_core::ROOT_ID,
                    props,
                }],
            );
            button.activate_action("nsh.activate", None).unwrap();
            flush(surface);
            assert_eq!(*events.lock().unwrap(), expected_press());

            events.lock().unwrap().clear();
            crate::gtk_test::apply(surface, &[MountItem::Remove { id: button.id() }]);
            button.activate_action("nsh.activate", None).unwrap();
            flush(surface);
            assert!(
                events.lock().unwrap().is_empty(),
                "a retained removed button cannot activate"
            );
        })
    }

    fn atspi_activate() {
        atspi_attempt(true);
    }

    fn atspi_attempt(enabled: bool) {
        let mut client = std::process::Command::new("python3")
            .arg("-I")
            .arg("-c")
            .arg(include_str!("atspi_test.py"))
            .args(if enabled { &[][..] } else { &["--blocked"][..] })
            .spawn()
            .expect("the AT-SPI client starts");
        let mut status = None;
        let finished = crate::gtk_test::wait_until(|| {
            status = client.try_wait().expect("the AT-SPI client can be polled");
            status.is_some()
        });
        if !finished {
            let _ = client.kill();
            let _ = client.wait();
            panic!("the AT-SPI client timed out");
        }
        assert!(status.unwrap().success(), "AT-SPI activation failed");
    }

    #[cfg(feature = "dev")]
    fn show_test_dialog(surface: &Rc<Surface>, sheet: bool) {
        crate::system::command(
            surface,
            nsh_core::ROOT_ID,
            &nsh_core::Command::Dialog(Box::new(nsh_core::AlertDialogRequest {
                id: 1,
                title: Some("Confirm".into()),
                message: None,
                buttons: vec![nsh_core::DialogButton {
                    text: "Done".into(),
                    style: nsh_core::DialogButtonStyle::Default,
                }],
                cancelable: false,
                sheet,
                input: None,
            })),
        );
    }

    #[test]
    #[cfg(feature = "dev")]
    #[ignore = "requires an AT-SPI session bus, Python 3 and libatspi"]
    fn atspi_activation_respects_system_dialogs() {
        assert!(
            with_activation(|surface, button, events| {
                for sheet in [false, true] {
                    show_test_dialog(surface, sheet);
                    atspi_attempt(false);
                    flush(surface);
                    assert!(events.lock().unwrap().is_empty(), "dialog sheet={sheet}");
                    let window = button.root().unwrap().downcast::<gtk::Window>().unwrap();
                    assert!(
                        gtk::prelude::GtkWindowExt::focus(&window)
                            .is_some_and(|w| !w.is::<NshView>())
                    );
                    real_key(&window);
                    assert!(crate::gtk_test::wait_until(|| {
                        !crate::system::blocks_activation(button)
                    }));
                    flush(surface);
                    assert!(
                        events.lock().unwrap().is_empty(),
                        "Return answers the native dialog"
                    );
                    atspi_activate();
                    flush(surface);
                    assert_eq!(*events.lock().unwrap(), expected_press());
                    events.lock().unwrap().clear();
                }
            })
            .is_some()
        );
    }

    struct AtspiClient {
        child: std::process::Child,
        lines: std::sync::mpsc::Receiver<String>,
    }

    impl AtspiClient {
        fn new() -> Self {
            use std::io::BufRead;
            let mut child = std::process::Command::new("python3")
                .args(["-I", "-c", include_str!("atspi_test.py"), "--interactive"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let output = child.stdout.take().unwrap();
            let (send, lines) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                for line in std::io::BufReader::new(output).lines() {
                    if send.send(line.unwrap()).is_err() {
                        break;
                    }
                }
            });
            Self { child, lines }
        }

        fn attempt(&mut self, enabled: bool) {
            use std::io::Write;
            writeln!(self.child.stdin.as_mut().unwrap(), "{}", u8::from(enabled)).unwrap();
            let mut reply = None;
            assert!(
                crate::gtk_test::wait_until(|| {
                    reply = self.lines.try_recv().ok();
                    if let Some(status) = self.child.try_wait().unwrap() {
                        assert!(status.success(), "persistent AT-SPI client failed");
                    }
                    reply.is_some()
                }),
                "persistent AT-SPI client timed out"
            );
            println!("{}", reply.unwrap());
        }
    }

    impl Drop for AtspiClient {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    #[test]
    #[ignore = "requires an AT-SPI session bus, Python 3 and libatspi"]
    fn atspi_activation_queries_a_retained_action_live() {
        assert!(
            with_activation(|surface, button, events| {
                let mut client = AtspiClient::new();
                client.attempt(true);
                flush(surface);
                assert_eq!(*events.lock().unwrap(), expected_press());
                events.lock().unwrap().clear();
                button.set_can_target(false);
                client.attempt(false);
                flush(surface);
                assert!(events.lock().unwrap().is_empty());
                button.set_can_target(true);
                client.attempt(true);
                flush(surface);
                assert_eq!(*events.lock().unwrap(), expected_press());
                events.lock().unwrap().clear();
                surface.root.set_can_target(false);
                client.attempt(false);
                surface.root.set_can_target(true);
                client.attempt(true);
                flush(surface);
                assert_eq!(*events.lock().unwrap(), expected_press());
                events.lock().unwrap().clear();
                let modal = present_modal(surface, 9000, nsh_core::ROOT_ID);
                client.attempt(false);
                flush(surface);
                assert!(events.lock().unwrap().is_empty());
                crate::gtk_test::apply(surface, &[MountItem::Remove { id: modal.id() }]);
                crate::navigation::end_batch(surface);
                client.attempt(true);
                flush(surface);
                assert_eq!(*events.lock().unwrap(), expected_press());
            })
            .is_some()
        );
    }

    #[test]
    fn activation_delivers_one_press_without_keyboard_focus() {
        let _ = activation_case(|button| button.activate_action("nsh.activate", None).unwrap());
    }

    #[test]
    fn activation_queries_fail_closed_during_mutations() {
        with_activation(|surface, button, events| {
            use gtk::{gio::subclass::prelude::ActionGroupImpl, glib::subclass::prelude::*};
            let group = button.state().access.activation.clone().unwrap();
            assert!(group.is_action_enabled("activate"));
            assert!(!group.has_action("item-1"));
            assert!(group.imp().query_action("item-1").is_none());
            let parent = gtk::gio::SimpleActionGroup::new();
            let fallback = gtk::gio::SimpleAction::new("activate", None);
            let calls = Rc::new(std::cell::Cell::new(0));
            let called = calls.clone();
            fallback.connect_activate(move |_, _| called.set(called.get() + 1));
            parent.add_action(&fallback);
            let window = button.root().unwrap().downcast::<gtk::Window>().unwrap();
            window.insert_action_group("nsh", Some(&parent));
            let blocked = || {
                assert!(group.has_action("activate"));
                assert_eq!(
                    group.imp().query_action("activate"),
                    Some((false, None, None, None, None))
                );
                assert!(!group.is_action_enabled("activate"));
                button.activate_action("nsh.activate", None).unwrap();
                assert_eq!(calls.get(), 0, "a disabled local name never falls through");
            };
            {
                let _borrow = surface.mounter.borrow_mut();
                blocked();
            }
            {
                let _borrow = surface.windows.borrow_mut();
                blocked();
            }
            {
                let _borrow = surface.nav.borrow_mut();
                blocked();
            }
            {
                let _borrow = button.state_mut();
                blocked();
            }
            {
                let _borrow = surface.root.state_mut();
                blocked();
            }
            assert!(group.is_action_enabled("activate"));
            group.change_action_state("activate", &true.to_variant());
            group.activate_action("activate", Some(&true.to_variant()));
            flush(surface);
            assert!(events.lock().unwrap().is_empty());
            crate::gtk_test::apply(surface, &[MountItem::Remove { id: button.id() }]);
            blocked();
            let detached = NshView::new(9901, ViewKind::View);
            let dead_group = ActivationGroup::new(surface, &detached);
            drop(detached);
            assert_eq!(
                dead_group.imp().query_action("activate"),
                Some((false, None, None, None, None))
            );
        });
    }

    #[test]
    #[ignore = "requires an AT-SPI session bus, Python 3 and libatspi"]
    fn atspi_activation_delivers_one_press_without_keyboard_focus() {
        let ran = activation_case(|_| {
            atspi_activate();
        });
        assert!(ran.is_some(), "the AT-SPI test requires a GTK display");
    }

    fn present_modal(surface: &Rc<Surface>, id: NodeId, window: NodeId) -> NshView {
        let config = nsh_core::ModalConfig {
            animation: nsh_core::ModalAnimation::None,
            window,
            ..Default::default()
        };
        crate::gtk_test::apply(
            surface,
            &[
                MountItem::Create {
                    id,
                    kind: ViewKind::Modal,
                },
                MountItem::ModalConfig { id, config },
                MountItem::Insert {
                    parent: window,
                    child: id,
                    before: None,
                },
            ],
        );
        crate::navigation::end_batch(surface);
        let modal = crate::gtk_test::view(surface, id);
        assert!(crate::gtk_test::wait_until(|| modal.is_mapped()));
        modal
    }

    #[test]
    fn activation_respects_targetability_changes() {
        with_activation(|surface, button, events| {
            button.set_can_target(false);
            button.activate_action("nsh.activate", None).unwrap();
            flush(surface);
            assert!(events.lock().unwrap().is_empty(), "untargetable button");
            button.set_can_target(true);
            surface.root.set_can_target(false);
            button.activate_action("nsh.activate", None).unwrap();
            flush(surface);
            assert!(events.lock().unwrap().is_empty(), "untargetable ancestor");
            surface.root.set_can_target(true);
            button.activate_action("nsh.activate", None).unwrap();
            flush(surface);
            assert_eq!(*events.lock().unwrap(), expected_press());
        });
    }

    #[test]
    fn activation_stays_inside_the_newest_modal() {
        with_activation(|surface, button, events| {
            let modal = present_modal(surface, 9000, nsh_core::ROOT_ID);
            assert!(button.is_mapped());
            button.activate_action("nsh.activate", None).unwrap();
            flush(surface);
            assert!(
                events.lock().unwrap().is_empty(),
                "background button under a modal"
            );
            crate::gtk_test::apply(
                surface,
                &[MountItem::Insert {
                    parent: modal.id(),
                    child: button.id(),
                    before: None,
                }],
            );
            assert!(crate::gtk_test::wait_until(|| button.is_mapped()));
            button.activate_action("nsh.activate", None).unwrap();
            flush(surface);
            assert_eq!(*events.lock().unwrap(), expected_press());
        });
    }

    fn keyboard_activate(button: &NshView) -> bool {
        crate::key_focus::focus(button);
        assert!(button.is_focus());
        let window = button.root().unwrap().downcast::<gtk::Window>().unwrap();
        let controllers = window.observe_controllers();
        (0..controllers.n_items()).any(|i| {
            controllers
                .item(i)
                .and_downcast::<gtk::EventControllerKey>()
                .is_some_and(|keys| {
                    keys.emit_by_name::<bool>(
                        "key-pressed",
                        &[
                            &gtk::gdk::Key::Return,
                            &0_u32,
                            &gtk::gdk::ModifierType::empty(),
                        ],
                    )
                })
        })
    }

    #[test]
    fn activation_payload_matches_keyboard() {
        with_activation(|surface, button, events| {
            assert!(keyboard_activate(button));
            flush(surface);
            assert_eq!(*events.lock().unwrap(), expected_press());
            events.lock().unwrap().clear();
            crate::key_focus::blur(button);
            button.activate_action("nsh.activate", None).unwrap();
            flush(surface);
            assert_eq!(*events.lock().unwrap(), expected_press());
            assert!(!button.is_focus());
        });
    }

    #[test]
    fn activation_keyboard_keeps_its_accessibility_admission() {
        with_activation(|surface, button, events| {
            let mut props = button.state().props.clone();
            props.accessibility.accessible = Some(false);
            crate::gtk_test::apply(
                surface,
                &[MountItem::ViewProps {
                    id: button.id(),
                    props,
                }],
            );
            let mut props = surface.root.state().props.clone();
            props.accessibility.hidden = true;
            crate::gtk_test::apply(
                surface,
                &[MountItem::ViewProps {
                    id: nsh_core::ROOT_ID,
                    props,
                }],
            );
            assert!(keyboard_activate(button));
            flush(surface);
            assert_eq!(*events.lock().unwrap(), expected_press());
        });
    }

    /// `setAccessibilityFocus` on a heading while a button has the
    /// keyboard focus: the keyboard focus stays on the button. Where GTK
    /// can say so (4.18 on), the screen reader's focus moves to the heading
    /// (AT-SPI's `focusable` and `focused` states, as GTK reads them),
    /// another heading takes it over and the keyboard focus moving takes it
    /// back; before, the heading is read out (`reading`).
    #[test]
    fn accessibility_focus_on_a_heading_moves_only_the_screen_readers() {
        use gtk::AccessiblePlatformState::{Focusable, Focused};

        fn has(view: &NshView, state: gtk::AccessiblePlatformState) -> bool {
            use gtk::glib::translate::{IntoGlib, ToGlibPtr};
            // SAFETY: GTK's getter, given a live accessible.
            unsafe {
                gtk::ffi::gtk_accessible_get_platform_state(
                    view.upcast_ref::<gtk::Accessible>().to_glib_none().0,
                    state.into_glib(),
                ) != 0
            }
        }

        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            let mut press = EventMask::default();
            press.set(EventKind::Press, true);
            for (id, label, events) in [
                (2, Some("Send"), press),
                (4, Some("Inbox"), EventMask::default()),
                (6, Some("Archive"), EventMask::default()),
            ] {
                let mut props = nsh_core::ViewProps::default();
                props.accessibility.label = label.map(Arc::from);
                crate::gtk_test::apply(
                    &surface,
                    &[
                        MountItem::Create {
                            id,
                            kind: ViewKind::View,
                        },
                        MountItem::ViewProps {
                            id,
                            props: Box::new(props),
                        },
                        MountItem::Events { id, events },
                        MountItem::Frame {
                            id,
                            frame: crate::gtk_test::frame(0.0, id as f32 * 20.0, 100.0, 20.0),
                        },
                        MountItem::Insert {
                            parent: nsh_core::ROOT_ID,
                            child: id,
                            before: None,
                        },
                    ],
                );
            }
            let _window = TestWindow(crate::gtk_test::show(&surface));
            let (button, first, second) = (
                crate::gtk_test::view(&surface, 2),
                crate::gtk_test::view(&surface, 4),
                crate::gtk_test::view(&surface, 6),
            );
            let command = |id, command| {
                crate::gtk_test::apply(&surface, &[MountItem::Command { id, command }]);
            };
            assert!(crate::gtk_test::wait_until(
                || button.is_mapped() && second.is_mapped()
            ));
            command(2, nsh_core::Command::Focus);
            assert!(button.is_focus(), "the button takes the keyboard focus");
            assert!(!has(&first, Focused) && !has(&first, Focusable));
            assert_eq!(reading(&first), "Inbox");
            // A view without a label of its own reads the ones inside it.
            assert_eq!(reading(&surface.root), "Send Inbox Archive");

            let reported = super::platform_state_changed().is_some();
            command(4, nsh_core::Command::AccessibilityFocus);
            assert!(button.is_focus(), "the keyboard focus stays on the button");
            assert_eq!(has(&first, Focused), reported);
            assert_eq!(has(&first, Focusable), reported);

            command(6, nsh_core::Command::AccessibilityFocus);
            assert!(button.is_focus());
            assert!(!has(&first, Focused) && !has(&first, Focusable));
            assert_eq!(has(&second, Focused), reported);

            // The keyboard focus moves: the screen reader follows it again.
            command(2, nsh_core::Command::Blur);
            assert!(crate::gtk_test::wait_until(|| !button.is_focus()));
            assert!(!has(&second, Focused));
        });
    }

    #[test]
    fn activation_follows_listeners_without_changing_roles() {
        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            let mut events = EventMask::default();
            events.set(EventKind::Press, true);
            for (id, kind, label, role) in [
                (2, ViewKind::View, None, Gtk::Button),
                (3, ViewKind::Image, None, Gtk::Button),
                (4, ViewKind::Text, None, Gtk::Label),
                (5, ViewKind::Image, Some("Image"), Gtk::Img),
            ] {
                let mut props = nsh_core::ViewProps::default();
                props.accessibility.label = label.map(Arc::from);
                crate::gtk_test::apply(
                    &surface,
                    &[
                        MountItem::Create { id, kind },
                        MountItem::ViewProps {
                            id,
                            props: Box::new(props),
                        },
                        MountItem::Events { id, events },
                    ],
                );
                let view = crate::gtk_test::view(&surface, id);
                assert_eq!(view.accessible_role(), role);
                assert!(
                    view.state()
                        .access
                        .activation
                        .as_ref()
                        .unwrap()
                        .has_action("activate")
                );
            }
        });
    }

    fn pending_window(
        surface: &Rc<Surface>,
        id: NodeId,
        open: nsh_core::desktop::OpenWindow,
    ) -> (NshView, TestWindow) {
        crate::gtk_test::apply(
            surface,
            &[
                MountItem::Create {
                    id,
                    kind: ViewKind::Modal,
                },
                MountItem::Command {
                    id,
                    command: nsh_core::Command::Desktop(Box::new(
                        nsh_core::desktop::DesktopCommand::OpenWindow(Box::new(open)),
                    )),
                },
            ],
        );
        let root = crate::gtk_test::view(surface, id);
        let window = TestWindow(root.root().unwrap().downcast::<gtk::Window>().unwrap());
        (root, window)
    }

    fn show_window(surface: &Rc<Surface>, root: &NshView) {
        crate::window::batch_applied(surface);
        crate::window::batch_applied(surface);
        assert!(crate::gtk_test::wait_until(|| root.is_mapped()));
    }

    fn secondary_window(surface: &Rc<Surface>, id: NodeId) -> (NshView, TestWindow) {
        let pair = pending_window(surface, id, Default::default());
        show_window(surface, &pair.0);
        pair
    }

    fn native_modal_window(
        surface: &Rc<Surface>,
        id: NodeId,
        parent: NodeId,
    ) -> (NshView, TestWindow) {
        let mut open = nsh_core::desktop::OpenWindow::default();
        open.parent = Some(parent);
        open.options.modal = true;
        let pair = pending_window(surface, id, open);
        show_window(surface, &pair.0);
        assert!(pair.1.0.is_modal());
        let parent_window = crate::window::host_root(surface, parent)
            .root()
            .unwrap()
            .downcast::<gtk::Window>()
            .unwrap();
        assert_eq!(pair.1.0.transient_for().as_ref(), Some(&parent_window));
        pair
    }

    #[cfg(feature = "dev")]
    fn real_key(window: &gtk::Window) {
        let released = Rc::new(std::cell::Cell::new(false));
        let controllers: Vec<_> = gtk::Window::list_toplevels()
            .into_iter()
            .map(|window| {
                let keys = gtk::EventControllerKey::new();
                keys.set_propagation_phase(gtk::PropagationPhase::Capture);
                let released = released.clone();
                keys.connect_key_released(move |_, key, _, _| {
                    if key == gtk::gdk::Key::Return {
                        released.set(true);
                    }
                });
                window.add_controller(keys.clone());
                (window, keys)
            })
            .collect();
        crate::xtest::Xtest::with(|x| {
            x.focus(window);
            assert!(x.stroke(&[], 0xff0d));
        })
        .expect("real XTest is required");
        assert!(
            crate::gtk_test::wait_until(|| released.get()),
            "real Return release is observed"
        );
        for (window, keys) in controllers {
            window.remove_controller(&keys);
        }
    }

    fn move_to_window(surface: &Rc<Surface>, button: &NshView, parent: NodeId) {
        crate::gtk_test::apply(
            surface,
            &[MountItem::Insert {
                parent,
                child: button.id(),
                before: None,
            }],
        );
        assert!(crate::gtk_test::wait_until(|| button.is_mapped()));
    }

    #[test]
    #[ignore = "requires an AT-SPI session bus, Python 3 and libatspi"]
    fn atspi_activation_respects_native_modal_windows() {
        let ran = with_activation(|surface, button, events| {
            atspi_activate();
            flush(surface);
            assert_eq!(*events.lock().unwrap(), expected_press());
            events.lock().unwrap().clear();
            let (modal_root, modal_window) = native_modal_window(surface, 9600, nsh_core::ROOT_ID);
            assert!(button.is_mapped(), "the background button remains mapped");
            atspi_attempt(false);
            flush(surface);
            assert!(
                events.lock().unwrap().is_empty(),
                "a parented native modal blocks AT-SPI in its parent"
            );
            move_to_window(surface, button, modal_root.id());
            atspi_activate();
            flush(surface);
            assert_eq!(*events.lock().unwrap(), expected_press());
            events.lock().unwrap().clear();
            move_to_window(surface, button, nsh_core::ROOT_ID);
            modal_window.0.close();
            assert!(crate::gtk_test::wait_until(|| !modal_window.0.is_visible()));
            atspi_activate();
            flush(surface);
            assert_eq!(*events.lock().unwrap(), expected_press());
        });
        assert!(ran.is_some(), "the AT-SPI test requires a GTK display");
    }

    #[test]
    #[ignore = "requires an AT-SPI session bus, Python 3 and libatspi"]
    fn atspi_activation_native_modals_follow_transient_ownership() {
        let ran = with_activation(|surface, button, events| {
            let (parent_root, parent_window) =
                native_modal_window(surface, 9600, nsh_core::ROOT_ID);
            let (child_root, child_window) = native_modal_window(surface, 9700, parent_root.id());
            let (independent_root, _independent_window) = secondary_window(surface, 9800);
            let attempt = |parent: NodeId, expected: &[(EventKind, EventPayload)]| {
                move_to_window(surface, button, parent);
                atspi_attempt(!expected.is_empty());
                flush(surface);
                assert_eq!(*events.lock().unwrap(), expected, "window {parent}");
                events.lock().unwrap().clear();
            };
            let pressed = expected_press();
            attempt(nsh_core::ROOT_ID, &[]);
            attempt(parent_root.id(), &[]);
            attempt(child_root.id(), &pressed);
            attempt(independent_root.id(), &pressed);
            child_window.0.close();
            assert!(crate::gtk_test::wait_until(|| !child_window.0.is_visible()));
            attempt(parent_root.id(), &pressed);
            attempt(nsh_core::ROOT_ID, &[]);
            parent_window.0.close();
            assert!(crate::gtk_test::wait_until(|| !parent_window
                .0
                .is_visible()));
            attempt(nsh_core::ROOT_ID, &pressed);
            attempt(independent_root.id(), &pressed);
        });
        assert!(ran.is_some(), "the AT-SPI test requires a GTK display");
    }

    #[test]
    fn activation_native_modals_follow_visibility_and_modality() {
        with_activation(|surface, button, _events| {
            let mut open = nsh_core::desktop::OpenWindow::default();
            open.parent = Some(nsh_core::ROOT_ID);
            open.options.modal = true;
            let (root, window) = pending_window(surface, 9600, open);
            assert!(!window.0.is_visible());
            assert!(
                can_activate(surface, button),
                "an unshown modal does not block"
            );
            show_window(surface, &root);
            assert!(
                !can_activate(surface, button),
                "the shown modal blocks its parent"
            );
            let hide =
                nsh_core::desktop::DesktopCommand::Request(nsh_core::desktop::WindowRequest::Hide);
            crate::window::command(surface, root.id(), Some(&root), &hide);
            assert!(!window.0.is_visible());
            assert!(
                can_activate(surface, button),
                "a hidden modal does not block"
            );
            let mut open = nsh_core::desktop::OpenWindow::default();
            open.parent = Some(nsh_core::ROOT_ID);
            let (root, window) = pending_window(surface, 9700, open);
            show_window(surface, &root);
            assert!(!window.0.is_modal());
            assert!(
                can_activate(surface, button),
                "a shown nonmodal transient does not block"
            );
        });
    }

    #[test]
    fn activation_deferred_control_rechecks_native_modal_admission() {
        with_activation(|surface, button, events| {
            let control = window_control(surface);
            let window = button.root().unwrap().downcast::<gtk::Window>().unwrap();
            let count = count_closes(&window);
            control.activate_action("nsh.activate", None).unwrap();
            let (_root, modal) = native_modal_window(surface, 9600, nsh_core::ROOT_ID);
            let settled = Rc::new(std::cell::Cell::new(false));
            let idle = settled.clone();
            gtk::glib::idle_add_local_once(move || idle.set(true));
            assert!(crate::gtk_test::wait_until(|| settled.get()));
            assert_eq!(
                count.get(),
                0,
                "a new modal cancels the pending native operation"
            );
            modal.0.close();
            assert!(crate::gtk_test::wait_until(|| !modal.0.is_visible()));
            control.activate_action("nsh.activate", None).unwrap();
            assert!(crate::gtk_test::wait_until(|| count.get() == 1));
            flush(surface);
            assert!(events.lock().unwrap().is_empty());
        });
    }

    fn window_scope_case(activate: impl Fn(bool) + Send + 'static) -> Option<()> {
        with_activation(move |surface, button, events| {
            let (other_root, _window) = secondary_window(surface, 9100);
            crate::gtk_test::apply(
                surface,
                &[MountItem::Insert {
                    parent: other_root.id(),
                    child: button.id(),
                    before: None,
                }],
            );
            assert!(crate::gtk_test::wait_until(|| button.is_mapped()));
            present_modal(surface, 9000, nsh_core::ROOT_ID);
            activate(true);
            flush(surface);
            assert_eq!(*events.lock().unwrap(), expected_press());
            events.lock().unwrap().clear();
            let modal = present_modal(surface, 9200, other_root.id());
            activate(false);
            flush(surface);
            assert!(
                events.lock().unwrap().is_empty(),
                "the target window's modal blocks activation"
            );
            crate::gtk_test::apply(
                surface,
                &[MountItem::Insert {
                    parent: modal.id(),
                    child: button.id(),
                    before: None,
                }],
            );
            assert!(crate::gtk_test::wait_until(|| button.is_mapped()));
            present_modal(surface, 9300, nsh_core::ROOT_ID);
            activate(true);
            flush(surface);
            assert_eq!(*events.lock().unwrap(), expected_press());
        })
    }

    #[test]
    #[ignore = "requires an AT-SPI session bus, Python 3 and libatspi"]
    fn atspi_activation_uses_target_window_scope() {
        assert!(window_scope_case(atspi_attempt).is_some());
    }

    fn window_control(surface: &Rc<Surface>) -> NshView {
        let original = surface
            .mounter
            .borrow()
            .views
            .values()
            .find(|view| view.state().props.test_id.as_deref() == Some("activation"))
            .cloned()
            .unwrap();
        let mut props = original.state().props.clone();
        props.accessibility.label = Some("Ordinary".into());
        crate::gtk_test::apply(
            surface,
            &[MountItem::ViewProps {
                id: original.id(),
                props,
            }],
        );
        let mut props = nsh_core::ViewProps::default();
        props.accessibility.label = Some("Activate".into());
        props.window_control = Some(nsh_core::desktop::WindowControl::Close);
        props.focusable = Some(true);
        crate::gtk_test::apply(
            surface,
            &[
                MountItem::Create {
                    id: 9400,
                    kind: ViewKind::View,
                },
                MountItem::ViewProps {
                    id: 9400,
                    props: Box::new(props),
                },
                MountItem::Frame {
                    id: 9400,
                    frame: crate::gtk_test::frame(100.0, 0.0, 40.0, 40.0),
                },
                MountItem::Insert {
                    parent: nsh_core::ROOT_ID,
                    child: 9400,
                    before: None,
                },
            ],
        );
        let control = crate::gtk_test::view(surface, 9400);
        assert!(crate::gtk_test::wait_until(|| control.is_mapped()));
        assert_eq!(control.accessible_role(), Gtk::Button);
        control
    }

    fn count_closes(window: &gtk::Window) -> Rc<std::cell::Cell<u32>> {
        let count = Rc::new(std::cell::Cell::new(0));
        let closed = count.clone();
        window.connect_close_request(move |_| {
            closed.set(closed.get() + 1);
            gtk::glib::Propagation::Stop
        });
        count
    }

    #[test]
    fn activation_window_controls_are_deferred_and_rechecked() {
        with_activation(|surface, button, events| {
            let control = window_control(surface);
            let window = button.root().unwrap().downcast::<gtk::Window>().unwrap();
            let count = count_closes(&window);
            assert!(
                !keyboard_activate(&control),
                "keyboard keeps requiring a Press listener"
            );
            control.activate_action("nsh.activate", None).unwrap();
            assert_eq!(count.get(), 0, "native close is deferred");
            let mut props = control.state().props.clone();
            props.window_control = Some(nsh_core::desktop::WindowControl::Minimize);
            crate::gtk_test::apply(
                surface,
                &[MountItem::ViewProps {
                    id: control.id(),
                    props,
                }],
            );
            assert!(control.is_mapped());
            assert!(can_activate(surface, &control));
            let settled = Rc::new(std::cell::Cell::new(false));
            let idle = settled.clone();
            gtk::glib::idle_add_local_once(move || idle.set(true));
            assert!(crate::gtk_test::wait_until(|| settled.get()));
            assert_eq!(
                count.get(),
                0,
                "a retained action rechecks its window control"
            );
            let mut props = control.state().props.clone();
            props.window_control = Some(nsh_core::desktop::WindowControl::Close);
            crate::gtk_test::apply(
                surface,
                &[MountItem::ViewProps {
                    id: control.id(),
                    props,
                }],
            );
            control.activate_action("nsh.activate", None).unwrap();
            assert!(crate::gtk_test::wait_until(|| count.get() == 1));
            flush(surface);
            assert!(events.lock().unwrap().is_empty());
        });
    }

    #[test]
    fn activation_deferred_control_rechecks_its_window() {
        with_activation(|surface, button, events| {
            let control = window_control(surface);
            let main = button.root().unwrap().downcast::<gtk::Window>().unwrap();
            let main_closes = count_closes(&main);
            let (other_root, other_window) = secondary_window(surface, 9500);
            control.activate_action("nsh.activate", None).unwrap();
            // Reparent synchronously: draining the loop while unmapped would
            // let the pending operation reject for the wrong reason.
            crate::gtk_test::apply(
                surface,
                &[MountItem::Insert {
                    parent: other_root.id(),
                    child: control.id(),
                    before: None,
                }],
            );
            assert!(control.is_mapped());
            assert!(can_activate(surface, &control));
            assert_eq!(control.root().as_ref(), Some(other_window.0.upcast_ref()));
            let settled = Rc::new(std::cell::Cell::new(false));
            let idle = settled.clone();
            gtk::glib::idle_add_local_once(move || idle.set(true));
            assert!(crate::gtk_test::wait_until(|| settled.get()));
            assert_eq!(main_closes.get(), 0);
            assert!(main.is_visible());
            assert!(other_window.0.is_visible());
            control.activate_action("nsh.activate", None).unwrap();
            assert!(crate::gtk_test::wait_until(|| !other_window.0.is_visible()));
            assert!(main.is_visible());
            assert_eq!(main_closes.get(), 0);
            flush(surface);
            assert!(events.lock().unwrap().is_empty());
        });
    }

    fn stacked_modal_case(activate: impl Fn(&NshView, bool) + Send + 'static) -> Option<()> {
        with_activation(move |surface, button, events| {
            let older = present_modal(surface, 9000, nsh_core::ROOT_ID);
            move_to_window(surface, button, older.id());
            activate(button, true);
            flush(surface);
            assert_eq!(*events.lock().unwrap(), expected_press());
            events.lock().unwrap().clear();
            let newer = present_modal(surface, 9100, nsh_core::ROOT_ID);
            assert!(older.is_mapped());
            assert!(button.is_mapped());
            activate(button, false);
            flush(surface);
            assert!(events.lock().unwrap().is_empty());
            crate::gtk_test::apply(surface, &[MountItem::Remove { id: newer.id() }]);
            crate::navigation::end_batch(surface);
            activate(button, true);
            flush(surface);
            assert_eq!(*events.lock().unwrap(), expected_press());
        })
    }

    #[test]
    fn activation_respects_stacked_modals() {
        stacked_modal_case(|button, _| button.activate_action("nsh.activate", None).unwrap());
    }

    #[test]
    #[ignore = "requires an AT-SPI session bus, Python 3 and libatspi"]
    fn atspi_activation_respects_stacked_modals() {
        let ran = stacked_modal_case(|_, enabled| atspi_attempt(enabled));
        assert!(ran.is_some(), "the AT-SPI test requires a GTK display");
    }

    fn non_view_case(atspi: bool) -> Option<()> {
        let mut ran = None;
        for (root, kind, role) in [
            (
                nsh_engine::Root::of::<ImageActivation>(),
                ViewKind::Image,
                Gtk::Img,
            ),
            (
                nsh_engine::Root::of::<TextActivation>(),
                ViewKind::Text,
                Gtk::Label,
            ),
        ] {
            ran = with_root(root, move |surface, target, events| {
                assert_eq!(target.state().kind, kind);
                assert_eq!(target.accessible_role(), role);
                let window = target.root().unwrap().downcast::<gtk::Window>().unwrap();
                let focus = gtk::prelude::GtkWindowExt::focus(&window);
                if atspi {
                    atspi_activate();
                } else {
                    target.activate_action("nsh.activate", None).unwrap();
                }
                flush(surface);
                assert_eq!(*events.lock().unwrap(), expected_press());
                assert_eq!(gtk::prelude::GtkWindowExt::focus(&window), focus);
            });
        }
        ran
    }

    #[test]
    fn activation_delivers_non_view_press_payloads() {
        non_view_case(false);
    }

    #[test]
    #[ignore = "requires an AT-SPI session bus, Python 3 and libatspi"]
    fn atspi_activation_delivers_non_view_press_payloads() {
        assert!(
            non_view_case(true).is_some(),
            "the AT-SPI test requires a GTK display"
        );
    }

    #[test]
    #[ignore = "requires an AT-SPI session bus, Python 3 and libatspi"]
    fn atspi_activation_window_controls_without_press_listeners() {
        let ran = with_activation(|surface, button, events| {
            let control = window_control(surface);
            let window = button.root().unwrap().downcast::<gtk::Window>().unwrap();
            let main_closes = count_closes(&window);
            let (other_root, other_window) = secondary_window(surface, 9500);
            crate::gtk_test::apply(
                surface,
                &[MountItem::Insert {
                    parent: other_root.id(),
                    child: control.id(),
                    before: None,
                }],
            );
            assert!(crate::gtk_test::wait_until(|| control.is_mapped()));
            atspi_activate();
            assert!(crate::gtk_test::wait_until(|| !other_window.0.is_visible()));
            assert!(window.is_visible(), "the main window stays open");
            assert_eq!(main_closes.get(), 0, "the control acts on its own window");
            flush(surface);
            assert!(events.lock().unwrap().is_empty());
        });
        assert!(ran.is_some(), "the AT-SPI test requires a GTK display");
    }

    #[test]
    #[cfg(feature = "dev")]
    fn activation_input_wrapper_preserves_native_editing() {
        with_root(
            nsh_engine::Root::of::<InputActivation>(),
            |surface, input, events| {
                assert_eq!(input.state().kind, ViewKind::Input);
                let window = input.root().unwrap().downcast::<gtk::Window>().unwrap();
                let (editor, rect) = {
                    let state = input.state();
                    let native = state
                        .natives
                        .iter()
                        .find(|native| native.widget.is::<gtk::Text>())
                        .unwrap();
                    (native.widget.clone(), native.rect)
                };
                let point = |x, y| {
                    input
                        .compute_point(&surface.root, &gtk::graphene::Point::new(x, y))
                        .unwrap()
                };
                let click = |point: gtk::graphene::Point| {
                    crate::input::simulate(
                        surface,
                        crate::input::Simulated::Down(point.x(), point.y()),
                    );
                    crate::input::simulate(
                        surface,
                        crate::input::Simulated::Up(point.x(), point.y()),
                    );
                    flush(surface);
                };
                assert!(crate::gtk_test::wait_until(|| editor.is_mapped()
                    && editor.width() > 0
                    && editor.height() > 0));
                let center = gtk::graphene::Point::new(
                    editor.width() as f32 / 2.0,
                    editor.height() as f32 / 2.0,
                );
                assert!(
                    editor
                        .pick(
                            center.x() as f64,
                            center.y() as f64,
                            gtk::PickFlags::DEFAULT
                        )
                        .is_some()
                );
                click(editor.compute_point(&surface.root, &center).unwrap());
                // The input hears its own press, and GTK still edits.
                let editor_press = events.lock().unwrap().clone();
                assert_eq!(
                    editor_press
                        .iter()
                        .map(|(kind, _)| *kind)
                        .collect::<Vec<_>>(),
                    [EventKind::PressDown, EventKind::PressUp, EventKind::Press],
                    "the input hears its press"
                );
                assert!(matches!(
                    editor_press.last(),
                    Some((_, EventPayload::Press(press))) if press.clicks == 1
                ));
                events.lock().unwrap().clear();
                assert!(crate::synth::focused_text(&window).is_some());
                crate::synth::type_text(&window, "native");
                let editable = editor.downcast::<gtk::Editable>().unwrap();
                assert_eq!(editable.text(), "native");
                flush(surface);
                assert!(events.lock().unwrap().is_empty());
                assert!(rect.origin.x.0 > 2.0 && rect.origin.y.0 > 2.0);
                click(point(2.0, 2.0));
                let pointer_events = events.lock().unwrap().clone();
                assert_eq!(
                    pointer_events
                        .iter()
                        .map(|(kind, _)| *kind)
                        .collect::<Vec<_>>(),
                    [EventKind::PressDown, EventKind::PressUp, EventKind::Press]
                );
                assert!(
                    pointer_events
                        .iter()
                        .all(|(_, payload)| matches!(payload, EventPayload::Press(_)))
                );
                events.lock().unwrap().clear();
                let focus = gtk::prelude::GtkWindowExt::focus(&window);
                input.activate_action("nsh.activate", None).unwrap();
                flush(surface);
                assert_eq!(*events.lock().unwrap(), expected_press());
                assert_eq!(gtk::prelude::GtkWindowExt::focus(&window), focus);
                crate::gtk_test::apply(
                    surface,
                    &[MountItem::Create {
                        id: 9900,
                        kind: ViewKind::Input,
                    }],
                );
                assert!(
                    crate::gtk_test::view(surface, 9900)
                        .state()
                        .access
                        .activation
                        .is_none()
                );
            },
        );
    }

    #[test]
    fn activation_keeps_parent_menu_actions_reachable() {
        with_activation(|_surface, button, _events| {
            let window = button.root().unwrap().downcast::<gtk::Window>().unwrap();
            let group = gtk::gio::SimpleActionGroup::new();
            let action = gtk::gio::SimpleAction::new("item-1", None);
            let calls = Rc::new(std::cell::Cell::new(0));
            let called = calls.clone();
            action.connect_activate(move |_, _| called.set(called.get() + 1));
            group.add_action(&action);
            window.insert_action_group("nsh", Some(&group));
            button.activate_action("nsh.item-1", None).unwrap();
            assert_eq!(calls.get(), 1);
        });
    }

    #[test]
    #[ignore = "requires an AT-SPI session bus, Python 3 and libatspi"]
    fn atspi_activation_blocks_background_and_untargetable_buttons() {
        let ran = with_activation(|surface, button, events| {
            let modal = present_modal(surface, 9000, nsh_core::ROOT_ID);
            assert!(button.is_mapped());
            atspi_attempt(false);
            flush(surface);
            assert!(
                events.lock().unwrap().is_empty(),
                "AT-SPI cannot press behind a modal"
            );
            crate::gtk_test::apply(
                surface,
                &[MountItem::Insert {
                    parent: modal.id(),
                    child: button.id(),
                    before: None,
                }],
            );
            assert!(crate::gtk_test::wait_until(|| button.is_mapped()));
            button.set_can_target(false);
            atspi_attempt(false);
            flush(surface);
            assert!(
                events.lock().unwrap().is_empty(),
                "AT-SPI cannot press an untargetable button"
            );
            button.set_can_target(true);
            modal.set_can_target(false);
            atspi_attempt(false);
            flush(surface);
            assert!(
                events.lock().unwrap().is_empty(),
                "AT-SPI cannot press below an untargetable ancestor"
            );
            modal.set_can_target(true);
            atspi_activate();
            flush(surface);
            assert_eq!(*events.lock().unwrap(), expected_press());
            assert!(!button.is_focus());
        });
        assert!(ran.is_some(), "the AT-SPI test requires a GTK display");
    }

    fn gtk_sensitivity_case(scope: &'static str) {
        with_activation(move |surface, button, events| {
            let group = button.state().access.activation.clone().unwrap();
            let window = button.root().unwrap().downcast::<gtk::Window>().unwrap();
            let target: gtk::Widget = match scope {
                "target" => button.clone().upcast(),
                "ancestor" => surface.root.clone().upcast(),
                "window" => window.upcast(),
                _ => unreachable!(),
            };
            group.activate_action("activate", None);
            flush(surface);
            assert_eq!(*events.lock().unwrap(), expected_press());
            events.lock().unwrap().clear();
            target.set_sensitive(false);
            assert!(button.is_mapped() && button.can_target());
            assert!(!button.is_sensitive());
            assert!(!button.state().props.accessibility.state.disabled);
            // Call the group directly: GTK's AT bridge cannot mask a missing
            // activation-time check of inherited native sensitivity.
            group.activate_action("activate", None);
            flush(surface);
            assert!(
                events.lock().unwrap().is_empty(),
                "GTK-insensitive {scope} dispatched {:?}",
                *events.lock().unwrap()
            );
            assert!(!group.is_action_enabled("activate"));
            target.set_sensitive(true);
            assert!(button.is_sensitive());
            assert!(group.is_action_enabled("activate"));
            group.activate_action("activate", None);
            flush(surface);
            assert_eq!(*events.lock().unwrap(), expected_press());
        });
    }

    #[test]
    fn activation_gtk_sensitivity_target() {
        gtk_sensitivity_case("target");
    }

    #[test]
    fn activation_gtk_sensitivity_ancestor() {
        gtk_sensitivity_case("ancestor");
    }

    #[test]
    fn activation_gtk_sensitivity_window() {
        gtk_sensitivity_case("window");
    }

    #[test]
    fn activation_gtk_sensitivity_deferred_close() {
        with_activation(|surface, button, events| {
            let control = window_control(surface);
            let window = button.root().unwrap().downcast::<gtk::Window>().unwrap();
            let closes = count_closes(&window);
            assert!(control.is_sensitive());
            control.activate_action("nsh.activate", None).unwrap();
            window.set_sensitive(false);
            assert!(control.is_mapped() && control.can_target());
            assert!(!control.is_sensitive());
            assert_eq!(
                control.state().props.window_control,
                Some(nsh_core::desktop::WindowControl::Close)
            );
            let done = Rc::new(std::cell::Cell::new(false));
            let complete = done.clone();
            gtk::glib::idle_add_local_once(move || complete.set(true));
            assert!(crate::gtk_test::wait_until(|| done.get()));
            assert_eq!(
                closes.get(),
                0,
                "a newly insensitive host cancels pending Close"
            );
            window.set_sensitive(true);
            control.activate_action("nsh.activate", None).unwrap();
            assert!(crate::gtk_test::wait_until(|| closes.get() == 1));
            flush(surface);
            assert!(events.lock().unwrap().is_empty());
        });
    }

    #[test]
    #[ignore = "requires an AT-SPI session bus, Python 3 and libatspi"]
    fn atspi_activation_gtk_sensitivity_dynamic() {
        assert!(
            with_activation(|surface, button, events| {
                let window = button.root().unwrap().downcast::<gtk::Window>().unwrap();
                let mut client = AtspiClient::new();
                client.attempt(true);
                flush(surface);
                assert_eq!(*events.lock().unwrap(), expected_press());
                events.lock().unwrap().clear();
                for target in [
                    button.clone().upcast::<gtk::Widget>(),
                    surface.root.clone().upcast(),
                    window.upcast(),
                ] {
                    target.set_sensitive(false);
                    assert!(button.is_mapped() && !button.is_sensitive());
                    client.attempt(false);
                    flush(surface);
                    assert!(events.lock().unwrap().is_empty());
                    target.set_sensitive(true);
                    client.attempt(true);
                    flush(surface);
                    assert_eq!(*events.lock().unwrap(), expected_press());
                    events.lock().unwrap().clear();
                }
            })
            .is_some()
        );
    }

    fn with_role(role: Role) -> Accessibility {
        Accessibility {
            role,
            ..Default::default()
        }
    }

    #[test]
    fn roles() {
        let none = Accessibility::default();
        assert_eq!(role_for(&none, ViewKind::View, false), Gtk::Generic);
        assert_eq!(role_for(&none, ViewKind::Text, false), Gtk::Label);
        assert_eq!(role_for(&none, ViewKind::View, true), Gtk::Button);
        assert_eq!(role_for(&none, ViewKind::Image, false), Gtk::Generic);
        let not_element = Accessibility {
            accessible: Some(false),
            ..Default::default()
        };
        assert_eq!(role_for(&not_element, ViewKind::View, true), Gtk::Generic);
        let labelled = Accessibility {
            label: Some("Logo".into()),
            ..Default::default()
        };
        assert_eq!(role_for(&labelled, ViewKind::Image, false), Gtk::Img);
        assert_eq!(role_for(&labelled, ViewKind::View, false), Gtk::Group);
        assert_eq!(role_for(&labelled, ViewKind::View, true), Gtk::Button);
        for (role, gtk) in [
            (Role::Button, Gtk::Button),
            (Role::ImageButton, Gtk::Button),
            (Role::Link, Gtk::Link),
            (Role::Header, Gtk::Heading),
            (Role::Adjustable, Gtk::Slider),
            (Role::Checkbox, Gtk::Checkbox),
            (Role::Switch, Gtk::Switch),
            (Role::Tab, Gtk::Tab),
            (Role::Tablist, Gtk::TabList),
            (Role::Search, Gtk::SearchBox),
            (Role::Textbox, Gtk::TextBox),
            (Role::Status, Gtk::Status),
            (Role::Progressbar, Gtk::ProgressBar),
            (Role::List, Gtk::List),
            (Role::ListItem, Gtk::ListItem),
            (Role::Listbox, Gtk::ListBox),
            (Role::Option, Gtk::Option),
        ] {
            assert_eq!(
                role_for(&with_role(role), ViewKind::View, false),
                gtk,
                "{role:?}"
            );
        }
        // An explicit role wins over the text view's.
        assert_eq!(
            role_for(&with_role(Role::Header), ViewKind::Text, false),
            Gtk::Heading
        );
        let checked_item = Accessibility {
            role: Role::Menuitem,
            state: AccessibilityState {
                checked: Some(Checked::True),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            role_for(&checked_item, ViewKind::View, false),
            Gtk::MenuItemCheckbox
        );
        for (role, gtk) in [
            (Role::Group, Gtk::Group),
            (Role::Region, Gtk::Region),
            (Role::Navigation, Gtk::Navigation),
            (Role::Tree, Gtk::Tree),
            (Role::TreeItem, Gtk::TreeItem),
            (Role::MenuItemCheckbox, Gtk::MenuItemCheckbox),
            (Role::MenuItemRadio, Gtk::MenuItemRadio),
            (Role::Dialog, Gtk::Dialog),
            (Role::AlertDialog, Gtk::AlertDialog),
            (Role::TabPanel, Gtk::TabPanel),
            (Role::Splitter, Gtk::Separator),
        ] {
            assert_eq!(
                role_for(&with_role(role), ViewKind::View, false),
                gtk,
                "{role:?}"
            );
        }
        assert!(is_range(Gtk::Separator));
    }

    /// A button's pressed state is GTK's `Pressed`; a level is kept.
    #[test]
    fn pressed_and_level() {
        let toggle = Accessibility {
            role: Role::Button,
            level: Some(2),
            state: AccessibilityState {
                pressed: Some(Checked::Mixed),
                ..Default::default()
            },
            ..Default::default()
        };
        let s = spec_for(&toggle, ViewKind::View, true, None, false);
        assert_eq!(s.role, Gtk::Button);
        assert_eq!(s.checked, Some(Checked::Mixed));
        assert_eq!(s.level, Some(2));
        // Outside buttons, a pressed state is not a checked one.
        let checkbox = Accessibility {
            role: Role::Checkbox,
            ..toggle
        };
        assert_eq!(
            spec_for(&checkbox, ViewKind::View, true, None, false).checked,
            None
        );
    }

    /// An invalid field is AT-SPI's invalid entry (GTK's `Invalid`).
    #[test]
    fn invalid() {
        let field = Accessibility {
            label: Some("Email".into()),
            state: AccessibilityState {
                invalid: true,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(spec_for(&field, ViewKind::Input, false, None, false).flag(FLAG_INVALID));
        assert!(
            !spec_for(&with_role(Role::Button), ViewKind::View, true, None, false)
                .flag(FLAG_INVALID)
        );
    }

    /// A required field maps to GTK's `Required` accessible property.
    #[test]
    fn required() {
        let field = Accessibility {
            label: Some("Email".into()),
            state: AccessibilityState {
                required: true,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(spec_for(&field, ViewKind::Input, false, None, false).flag(FLAG_REQUIRED));
        assert!(
            !spec_for(&with_role(Role::Button), ViewKind::View, true, None, false)
                .flag(FLAG_REQUIRED)
        );
    }

    #[test]
    fn labels_and_values() {
        // A text view reads its text unless it has a label.
        let s = spec_for(
            &with_role(Role::Header),
            ViewKind::Text,
            false,
            Some("Title"),
            false,
        );
        assert_eq!(s.label.as_deref(), Some("Title"));
        let labelled = Accessibility {
            label: Some("Label".into()),
            hint: Some("Opens it".into()),
            ..Default::default()
        };
        let s = spec_for(&labelled, ViewKind::Text, false, Some("Title"), false);
        assert_eq!(s.label.as_deref(), Some("Label"));
        assert_eq!(s.description.as_deref(), Some("Opens it"));

        let value = AccessibilityValue {
            min: Some(0.0),
            max: Some(10.0),
            now: Some(3.0),
            text: Some("3 of 10".into()),
            ..Default::default()
        };
        let slider = Accessibility {
            role: Role::Adjustable,
            value: Some(value.clone()),
            ..Default::default()
        };
        let s = spec_for(&slider, ViewKind::View, false, None, false);
        assert_eq!(s.range.as_ref().and_then(|r| r.now), Some(3.0));
        assert_eq!(s.description, None);
        // Outside range roles the value is part of the description.
        let button = Accessibility {
            role: Role::Button,
            hint: Some("Plays".into()),
            value: Some(value),
            ..Default::default()
        };
        let s = spec_for(&button, ViewKind::View, false, None, false);
        assert_eq!(s.range, None);
        assert_eq!(s.description.as_deref(), Some("3 of 10. Plays"));
        // The app's description goes between the value and the hint.
        let described = Accessibility {
            description: Some("The whole album".into()),
            ..button
        };
        let s = spec_for(&described, ViewKind::View, false, None, false);
        assert_eq!(
            s.description.as_deref(),
            Some("3 of 10. The whole album. Plays")
        );
        let dialog = Accessibility {
            role: Role::AlertDialog,
            label: Some("Delete file?".into()),
            description: Some("This can't be undone.".into()),
            ..Default::default()
        };
        let s = spec_for(&dialog, ViewKind::View, false, None, false);
        assert_eq!(s.description.as_deref(), Some("This can't be undone."));
    }

    /// `visibility: hidden` hides the view and its subtree as
    /// `accessibilityElementsHidden` does, whatever the view is.
    #[test]
    fn a_hidden_style_hides_the_subtree() {
        let labelled = Accessibility {
            label: Some("Save".into()),
            ..Default::default()
        };
        let none = Accessibility::default();
        for (a, kind, pressable, text) in [
            (&labelled, ViewKind::View, true, None),
            (&none, ViewKind::Text, false, Some("Title")),
            (&none, ViewKind::View, false, None),
        ] {
            let shown = spec_for(a, kind, pressable, text, false);
            assert!(!shown.flag(FLAG_HIDDEN), "{kind:?}");
            let hidden = spec_for(a, kind, pressable, text, true);
            assert!(hidden.flag(FLAG_HIDDEN), "{kind:?}");
            assert_eq!(hidden.role, shown.role, "only hidden changes");
        }
    }

    #[test]
    fn interior_nul_in_accessibility_text_does_not_panic() {
        use crate::gtk_test::{apply, run, surface, view};
        run(|| {
            let s = surface();
            let mut props = nsh_core::ViewProps::default();
            props.accessibility.role = Role::Adjustable;
            props.accessibility.label = Some("vol\0ume".into());
            props.accessibility.description = Some("desc\0ription".into());
            props.accessibility.value = Some(AccessibilityValue {
                min: Some(0.0),
                max: Some(100.0),
                now: Some(50.0),
                text: Some("50\0%".into()),
                ..Default::default()
            });
            props.accessibility.live_region = LiveRegion::Polite;
            apply(
                &s,
                &[
                    MountItem::Create {
                        id: 2,
                        kind: ViewKind::View,
                    },
                    MountItem::Insert {
                        parent: nsh_core::ROOT_ID,
                        child: 2,
                        before: None,
                    },
                    MountItem::ViewProps {
                        id: 2,
                        props: Box::new(props),
                    },
                ],
            );
            let v = view(&s, 2);
            announce(v.upcast_ref::<gtk::Accessible>(), "hello\0world");
            assert_eq!(reading(&v), "vol\u{fffd}ume");
        });
    }

    #[test]
    fn editor_document_value_is_excluded_from_description() {
        let mut editor = Accessibility {
            role: Role::Textbox,
            description: Some("Source code".into()),
            value: Some(AccessibilityValue {
                text: Some("fn main() {}".into()),
                text_selection: Some((0, 0)),
                ..Default::default()
            }),
            ..Default::default()
        };
        let spec = spec_for(&editor, ViewKind::View, false, None, false);
        assert_eq!(spec.description.as_deref(), Some("Source code"));

        // Non-editor non-range values still contribute to the description.
        editor.value.as_mut().unwrap().text_selection = None;
        let spec = spec_for(&editor, ViewKind::View, false, None, false);
        assert_eq!(
            spec.description.as_deref(),
            Some("fn main() {}. Source code")
        );
    }

    #[test]
    fn gtk_maps_has_popup_orientation_and_modal_properties() {
        use gtk::glib::translate::{IntoGlib, from_glib_full};

        use crate::gtk_test::{apply, run, surface, view};
        run(|| {
            let s = surface();
            let mut props = nsh_core::ViewProps::default();
            props.accessibility.role = Role::Dialog;
            props.accessibility.state.has_popup = true;
            props.accessibility.orientation = Some(nsh_core::geometry::Axis::Vertical);
            apply(
                &s,
                &[
                    MountItem::Create {
                        id: 2,
                        kind: ViewKind::View,
                    },
                    MountItem::Insert {
                        parent: nsh_core::ROOT_ID,
                        child: 2,
                        before: None,
                    },
                    MountItem::ViewProps {
                        id: 2,
                        props: Box::new(props),
                    },
                ],
            );
            let v = view(&s, 2);
            let ptr = v.upcast_ref::<gtk::Accessible>().as_ptr();
            // SAFETY: GTK checks the accessible property against a matching value type.
            unsafe {
                let check_prop = |prop: gtk::ffi::GtkAccessibleProperty, val: i32| {
                    from_glib_full::<_, Option<gtk::glib::GString>>(
                        gtk::ffi::gtk_test_accessible_check_property(ptr, prop, val),
                    )
                };
                assert_eq!(
                    check_prop(gtk::ffi::GTK_ACCESSIBLE_PROPERTY_HAS_POPUP, 1),
                    None
                );
                // A plain view with role="dialog" is not modal.
                assert_eq!(
                    gtk::ffi::gtk_test_accessible_has_property(
                        ptr,
                        gtk::ffi::GTK_ACCESSIBLE_PROPERTY_MODAL,
                    ),
                    0
                );
                assert_eq!(
                    check_prop(
                        gtk::ffi::GTK_ACCESSIBLE_PROPERTY_ORIENTATION,
                        gtk::Orientation::Vertical.into_glib(),
                    ),
                    None
                );
            }

            // Clearing has_popup and switching/clearing orientation updates and resets GTK properties.
            let mut next = nsh_core::ViewProps::default();
            next.accessibility.role = Role::Dialog;
            next.accessibility.orientation = Some(nsh_core::geometry::Axis::Horizontal);
            apply(
                &s,
                &[MountItem::ViewProps {
                    id: 2,
                    props: Box::new(next),
                }],
            );
            // SAFETY: GTK checks the updated accessible properties on the live view.
            unsafe {
                let check_prop = |prop: gtk::ffi::GtkAccessibleProperty, val: i32| {
                    from_glib_full::<_, Option<gtk::glib::GString>>(
                        gtk::ffi::gtk_test_accessible_check_property(ptr, prop, val),
                    )
                };
                assert_eq!(
                    check_prop(
                        gtk::ffi::GTK_ACCESSIBLE_PROPERTY_ORIENTATION,
                        gtk::Orientation::Horizontal.into_glib(),
                    ),
                    None
                );
                assert_eq!(
                    gtk::ffi::gtk_test_accessible_has_property(
                        ptr,
                        gtk::ffi::GTK_ACCESSIBLE_PROPERTY_HAS_POPUP,
                    ),
                    0
                );
            }

            let mut cleared = nsh_core::ViewProps::default();
            cleared.accessibility.role = Role::Dialog;
            apply(
                &s,
                &[MountItem::ViewProps {
                    id: 2,
                    props: Box::new(cleared),
                }],
            );
            // SAFETY: GTK checks that orientation was reset on the live view.
            unsafe {
                assert_eq!(
                    gtk::ffi::gtk_test_accessible_has_property(
                        ptr,
                        gtk::ffi::GTK_ACCESSIBLE_PROPERTY_ORIENTATION,
                    ),
                    0
                );
            }

            // A ViewKind::Modal is marked modal regardless of its role, even before ViewProps.
            apply(
                &s,
                &[MountItem::Create {
                    id: 3,
                    kind: ViewKind::Modal,
                }],
            );
            let modal = view(&s, 3);
            let modal_ptr = modal.upcast_ref::<gtk::Accessible>().as_ptr();
            // SAFETY: GTK checks the accessible property against a matching value type.
            unsafe {
                assert_eq!(
                    from_glib_full::<_, Option<gtk::glib::GString>>(
                        gtk::ffi::gtk_test_accessible_check_property(
                            modal_ptr,
                            gtk::ffi::GTK_ACCESSIBLE_PROPERTY_MODAL,
                            1,
                        ),
                    ),
                    None
                );
            }
            let mut modal_props = nsh_core::ViewProps::default();
            modal_props.accessibility.role = Role::Group;
            apply(
                &s,
                &[MountItem::ViewProps {
                    id: 3,
                    props: Box::new(modal_props),
                }],
            );
            // SAFETY: GTK checks that MODAL stays set after a role/props update.
            unsafe {
                assert_eq!(
                    from_glib_full::<_, Option<gtk::glib::GString>>(
                        gtk::ffi::gtk_test_accessible_check_property(
                            modal_ptr,
                            gtk::ffi::GTK_ACCESSIBLE_PROPERTY_MODAL,
                            1,
                        ),
                    ),
                    None
                );
            }
        });
    }
}
