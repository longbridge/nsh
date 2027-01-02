//! `nsh/base`'s `ContextMenu` given `items`, on iOS: the system's context
//! menu (`UIContextMenuInteraction`), made from the mounted items, which
//! change an open one too, and answered natively; the trigger is what the
//! system lifts, or the app's preview when it has one. JS hears about it
//! afterwards: `open`, then a chosen action's `select` with the app's id
//! (or `previewPress`), then `close`; an action that keeps the menu open is a `selectOpen`, told at
//! once.
//!
//! With `links`, it is the menu of a `TextView`'s link, made while the link
//! is held. The menus of links open from one interaction on the root view
//! (one more on each modal; [`LinkMenus`]), so a link and its view hold
//! nothing for theirs: such a link listens to `EventKind::Menu`. Held, it
//! lifts by its own lines (a linked image whole) and hears that event with
//! the finger's place; the component made in answer, which carries that
//! place (`at`), has what the menu shows ([`Held`]).

use std::{
    cell::{Cell, RefCell},
    ptr::NonNull,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime, MainThreadBound};
use nsh_core::{AttributedText, EventKind, EventPayload, JsonValue, NodeId, PayloadValue};
use nsh_engine::EngineControl;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
    rc::{Retained, Weak},
    runtime::ProtocolObject,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSCopying, NSObject, NSObjectProtocol};
use objc2_ui_kit::{
    UIBezierPath, UIContextMenuConfiguration, UIContextMenuInteraction,
    UIContextMenuInteractionAnimating, UIContextMenuInteractionAppearance,
    UIContextMenuInteractionCommitAnimating, UIContextMenuInteractionCommitStyle,
    UIContextMenuInteractionDelegate, UIDeferredMenuElement, UIInteraction, UIMenu, UIMenuElement,
    UIPreviewParameters, UIResponder, UITargetedPreview, UIView, UIViewController, UIWindow,
};

use crate::{
    component::{ComponentContext, ComponentFactory, NativeComponent},
    decor::PreviewBorder,
    native_view::NshView,
    system_menu_button::{
        Choose, Chosen, Entry, keep_item_order, menu_of, parse_items, update_open, whole_menu,
    },
    text_view::TextView,
};

/// One opening of the menu. UIKit runs a chosen action's handler around
/// the dismissal, in no order it promises, so the choice waits here for the
/// dismissal and both are told together, the choice first.
#[derive(Default)]
struct Opening {
    /// The chosen action's id (or the preview pressed), not told yet.
    chosen: RefCell<Option<Choice>>,
    /// The dismissal was told: a choice now is told at once.
    ended: Cell<bool>,
}

/// What the user chose in the menu.
enum Choice {
    /// An action.
    Action(Chosen),
    /// The app's preview.
    Preview,
}

impl Choice {
    fn tell(self, context: &ComponentContext) {
        match self {
            Choice::Action(chosen) => chosen.tell(context),
            Choice::Preview => context.emit("previewPress", JsonValue::Null),
        }
    }
}

/// A link with a menu.
struct Link {
    node: NodeId,
    url: Arc<str>,
    lifted: Lifted,
}

/// What the system lifts of a link.
enum Lifted {
    /// The lines of a range of a text, while the view shows that text.
    Lines {
        view: Weak<TextView>,
        text: std::sync::Weak<AttributedText>,
        range: std::ops::Range<usize>,
    },
    /// A linked image.
    View(Weak<UIView>),
}

/// What fills in a menu shown before its actions are there.
type Fill = dyn Fn(NonNull<NSArray<UIMenuElement>>);

/// A link held: its menu, from the finger going down on it until the menu
/// went. The menu opens at once, and its actions come with the component
/// the app makes for it.
struct Held {
    link: Link,
    /// The finger's place, which the component made for it says too.
    at: (f32, f32),
    interaction: Weak<UIContextMenuInteraction>,
    opening: Rc<Opening>,
    /// The component with the menu's items, once there.
    menu: RefCell<Option<Weak<NshContextMenu>>>,
    /// The system asked for the actions before they were there.
    fill: RefCell<Option<RcBlock<Fill>>>,
    shown: Cell<bool>,
    /// The items changed before the menu was up.
    stale: Cell<bool>,
    /// The menu went.
    ended: Cell<bool>,
    preview_border: RefCell<Option<PreviewBorder>>,
}

thread_local! {
    /// The link held last: one finger opens one menu at a time.
    static HELD: RefCell<Option<Rc<Held>>> = const { RefCell::new(None) };
}

pub(crate) struct Ivars {
    entries: RefCell<Vec<Entry>>,
    title: RefCell<String>,
    disabled: Cell<bool>,
    /// The menu of a held link (`links`), and the place it was held at
    /// (`at`): it has no interaction of its own.
    links: Cell<bool>,
    at: Cell<Option<(f32, f32)>>,
    /// The link in the trigger whose menu the interaction shows, not the
    /// trigger's.
    held: RefCell<Option<Rc<Held>>>,
    /// The app gives a preview (`ContextMenu`'s `preview`).
    previews: Cell<bool>,
    /// The menu is up: from `willDisplay` to `willEnd`.
    shown: Cell<bool>,
    /// The items changed since the opening's menu was made, before it was
    /// up.
    stale: Cell<bool>,
    /// Menus going away: from `willEnd` until their `close` is told, after
    /// the dismissal animation. No menu opens meanwhile (#3158).
    ending: Rc<Ending>,
    context: ComponentContext,
    /// The interaction and the view it is on.
    interaction: RefCell<Option<(Retained<UIContextMenuInteraction>, Weak<UIView>)>>,
    /// The trigger the current menu is about: its preview.
    trigger: RefCell<Option<Weak<UIView>>>,
    /// Temporary border stroke swapped onto the lifted trigger for iOS 26+.
    preview_border: RefCell<Option<PreviewBorder>>,
    /// The opening the last configuration made, until its menu ends.
    opening: RefCell<Option<Rc<Opening>>>,
    /// The custom preview controller shown for the current opening, if any.
    active_preview: RefCell<Option<ActivePreview>>,
    /// Coalesced refresh generation and dirty/queued flags for `active_preview`.
    refresh: PreviewRefresh,
}

// Live `NshContextMenu` instances that currently hold an active custom
// preview controller. Empty whenever no custom preview is up so normal mount
// batches pay a single emptiness check.
thread_local! {
    static ACTIVE_PREVIEWS: RefCell<Vec<Weak<NshContextMenu>>> = const { RefCell::new(Vec::new()) };
}

/// The UIKit preview controller currently displayed for one menu opening.
/// Weak references avoid retain cycles and let UIKit release the preview if a
/// peek is cancelled before `willDisplay` without calling `willEnd`.
struct ActivePreview {
    controller: Weak<UIViewController>,
    image_view: Weak<UIView>,
    size: Cell<CGSize>,
    generation: u64,
}

/// Minimum interval between repeated redraws of the same live custom preview.
/// The first change after opening draws at once; further changes within this
/// window coalesce into one trailing redraw so rapid updates (such as streaming
/// text or ticking numbers) stay bounded without losing the final state.
const REFRESH_MIN_INTERVAL: Duration = Duration::from_millis(250);

/// How long a link's menu that is up waits for its actions. The view may
/// have left, or its text changed, before it heard of the hold: the menu
/// closes then.
const ACTIONS_WAIT: Duration = Duration::from_secs(1);

/// Small slack added past a UIKit / Core Animation nominal `delay + run_ms` so
/// the transaction commit and final presentation frame land before snapshotting.
const SETTLE_SLACK: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RefreshSchedule {
    generation: u64,
    token: u64,
    delay: Duration,
}

/// Converts a UIKit / Core Animation nominal `delay_ms + run_ms` into a settle
/// delay (including [`SETTLE_SLACK`] for transaction commit), or `None` when
/// the animation has no finite positive duration.
pub(crate) fn animation_settle_delay(delay_ms: f32, run_ms: f32) -> Option<Duration> {
    if !delay_ms.is_finite() || !run_ms.is_finite() || run_ms <= 0.0 {
        return None;
    }
    let total_ms = delay_ms.max(0.0) as f64 + run_ms as f64;
    // Cap at one hour so `DispatchTime::NOW.time(nanos as i64)` cannot overflow.
    let secs = (total_ms / 1000.0).min(3600.0);
    Some(Duration::from_secs_f64(secs) + SETTLE_SLACK)
}

/// Tracks one active custom preview's refresh generation, throttle window,
/// pending UIKit animation settle deadline, and coalesced redraw queue.
///
/// Each opening gets a fresh `generation`. Clearing the preview (on
/// `willEnd`, `willPerformPreviewAction`, `detach`, or a new opening) bumps
/// `generation` and clears `active`, so any immediate or delayed refresh
/// already queued on the main queue becomes a no-op and content changes during
/// dismissal never schedule another draw.
#[derive(Default)]
struct PreviewRefresh {
    active: Cell<bool>,
    generation: Cell<u64>,
    token: Cell<u64>,
    dirty: Cell<bool>,
    queued_at: Cell<Option<Instant>>,
    last_draw: Cell<Option<Instant>>,
    settle_at: Cell<Option<Instant>>,
}

impl PreviewRefresh {
    fn activate(&self) -> u64 {
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        self.token.set(self.token.get().wrapping_add(1));
        self.active.set(true);
        self.dirty.set(false);
        self.queued_at.set(None);
        self.last_draw.set(None);
        self.settle_at.set(None);
        generation
    }

    fn clear(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.token.set(self.token.get().wrapping_add(1));
        self.active.set(false);
        self.dirty.set(false);
        self.queued_at.set(None);
        self.last_draw.set(None);
        self.settle_at.set(None);
    }

    fn is_active(&self) -> bool {
        self.active.get()
    }

    fn is_dirty(&self) -> bool {
        self.dirty.get()
    }

    #[cfg(test)]
    fn is_queued(&self) -> bool {
        self.queued_at.get().is_some()
    }

    fn is_current(&self, generation: u64) -> bool {
        self.active.get() && self.generation.get() == generation
    }

    fn mark_dirty(&self) -> bool {
        if !self.active.get() {
            return false;
        }
        self.dirty.set(true);
        true
    }

    fn note_settle_at(&self, target: Instant) -> bool {
        if !self.active.get() {
            return false;
        }
        let next = self
            .settle_at
            .get()
            .map_or(target, |existing| existing.max(target));
        self.settle_at.set(Some(next));
        true
    }

    fn take_schedule(&self, now: Instant) -> Option<RefreshSchedule> {
        if !self.active.get() {
            return None;
        }
        let throttle_at = self
            .last_draw
            .get()
            .map_or(now, |last| last + REFRESH_MIN_INTERVAL);
        let desired_at = if self.dirty.get() {
            throttle_at.max(now)
        } else {
            self.settle_at.get()?.max(throttle_at).max(now)
        };
        if self
            .queued_at
            .get()
            .is_some_and(|scheduled| scheduled <= desired_at)
        {
            return None;
        }
        let token = self.token.get().wrapping_add(1);
        self.token.set(token);
        self.queued_at.set(Some(desired_at));
        Some(RefreshSchedule {
            generation: self.generation.get(),
            token,
            delay: desired_at.saturating_duration_since(now),
        })
    }

    fn begin(&self, generation: u64, token: u64, now: Instant) -> bool {
        if !self.is_current(generation)
            || self.queued_at.get().is_none()
            || self.token.get() != token
        {
            return false;
        }
        self.queued_at.set(None);
        self.dirty.set(false);
        if self.settle_at.get().is_some_and(|target| now >= target) {
            self.settle_at.set(None);
        }
        true
    }

    fn note_drawn(&self, generation: u64, now: Instant) {
        if self.is_current(generation) {
            self.last_draw.set(Some(now));
        }
    }
}

define_class!(
    /// A `ContextMenu`'s component view: no room, no touches, the delegate
    /// of the interaction it puts on the view around the trigger.
    #[unsafe(super(UIView, UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    struct NshContextMenu;

    impl NshContextMenu {
        #[unsafe(method(didMoveToWindow))]
        fn did_move_to_window(&self) {
            // SAFETY: calling the superclass implementation.
            let () = unsafe { msg_send![super(self), didMoveToWindow] };
            if self.window().is_some() {
                self.attach();
            }
        }

        // Leaving the window: the interaction leaves the view it is on, which
        // may stay (the component removed while the element around it
        // stays). Its superviews are still attached here.
        #[unsafe(method(willMoveToWindow:))]
        fn will_move_to_window(&self, window: Option<&UIWindow>) {
            if window.is_none() {
                self.detach();
            }
            // SAFETY: calling the superclass implementation.
            let () = unsafe { msg_send![super(self), willMoveToWindow: window] };
        }
    }

    unsafe impl NSObjectProtocol for NshContextMenu {}

    unsafe impl UIContextMenuInteractionDelegate for NshContextMenu {
        #[unsafe(method_id(contextMenuInteraction:configurationForMenuAtLocation:))]
        fn configuration_for_menu(
            &self,
            interaction: &UIContextMenuInteraction,
            location: CGPoint,
        ) -> Option<Retained<UIContextMenuConfiguration>> {
            self.configuration(interaction, location)
        }

        #[unsafe(method_id(contextMenuInteraction:configuration:highlightPreviewForItemWithIdentifier:))]
        fn highlight_preview(
            &self,
            _interaction: &UIContextMenuInteraction,
            _configuration: &UIContextMenuConfiguration,
            _identifier: &ProtocolObject<dyn NSCopying>,
        ) -> Option<Retained<UITargetedPreview>> {
            self.preview()
        }

        #[unsafe(method_id(contextMenuInteraction:configuration:dismissalPreviewForItemWithIdentifier:))]
        fn dismissal_preview(
            &self,
            _interaction: &UIContextMenuInteraction,
            _configuration: &UIContextMenuConfiguration,
            _identifier: &ProtocolObject<dyn NSCopying>,
        ) -> Option<Retained<UITargetedPreview>> {
            self.preview()
        }

        // Before iOS 16 the system asks for the previews without an item.
        #[unsafe(method_id(contextMenuInteraction:previewForHighlightingMenuWithConfiguration:))]
        fn highlighting_preview(
            &self,
            _interaction: &UIContextMenuInteraction,
            _configuration: &UIContextMenuConfiguration,
        ) -> Option<Retained<UITargetedPreview>> {
            self.preview()
        }

        #[unsafe(method_id(contextMenuInteraction:previewForDismissingMenuWithConfiguration:))]
        fn dismissing_preview(
            &self,
            _interaction: &UIContextMenuInteraction,
            _configuration: &UIContextMenuConfiguration,
        ) -> Option<Retained<UITargetedPreview>> {
            self.preview()
        }

        // The preview pressed: the menu goes (the app decides what the
        // press does), and the press is told with the dismissal, as a
        // chosen action is.
        #[unsafe(method(contextMenuInteraction:willPerformPreviewActionForMenuWithConfiguration:animator:))]
        fn will_perform_preview_action(
            &self,
            _interaction: &UIContextMenuInteraction,
            _configuration: &UIContextMenuConfiguration,
            animator: &ProtocolObject<dyn UIContextMenuInteractionCommitAnimating>,
        ) {
            self.clear_active_preview();
            animator.setPreferredCommitStyle(UIContextMenuInteractionCommitStyle::Dismiss);
            if self.ivars().held.borrow().is_some() {
                return;
            }
            if let Some(opening) = self.ivars().opening.borrow().clone() {
                opening.choose(Choice::Preview, &self.ivars().context);
            }
        }

        #[unsafe(method(contextMenuInteraction:willDisplayMenuForConfiguration:animator:))]
        fn will_display(
            &self,
            interaction: &UIContextMenuInteraction,
            _configuration: &UIContextMenuConfiguration,
            _animator: Option<&ProtocolObject<dyn UIContextMenuInteractionAnimating>>,
        ) {
            let ivars = self.ivars();
            if let Some(held) = &*ivars.held.borrow() {
                return held.show(self.mtm());
            }
            ivars.shown.set(true);
            if ivars.stale.take() {
                self.update_soon();
            }
            // Rich: a held finger, the lifted preview; compact: the
            // secondary button's menu at the pointer.
            let by = if interaction.menuAppearance() == UIContextMenuInteractionAppearance::Compact
            {
                "pointer"
            } else {
                "touch"
            };
            ivars.context.emit("open", JsonValue::from(by));
        }

        #[unsafe(method(contextMenuInteraction:willEndForConfiguration:animator:))]
        fn will_end(
            &self,
            _interaction: &UIContextMenuInteraction,
            _configuration: &UIContextMenuConfiguration,
            animator: Option<&ProtocolObject<dyn UIContextMenuInteractionAnimating>>,
        ) {
            self.clear_active_preview();
            let ivars = self.ivars();
            if let Some(held) = ivars.held.take() {
                return held.end(&ivars.ending, animator, self.mtm());
            }
            ivars.shown.set(false);
            let ending = ivars.ending.clone();
            ending.begin();
            let end = End {
                context: Some(ivars.context.clone()),
                opening: ivars.opening.take(),
                preview_border: ivars.preview_border.take(),
                ending,
            };
            end.with(animator, self.mtm());
        }
    }
);

/// The dismissals under way: begun at `willEnd`, finished once their
/// animation completed and `close` was told.
///
/// A hold while one is under way gets no menu: UIKit would ask for a lifted
/// preview of the trigger the dismissal is still animating, and lift a black
/// square around the touch instead. The hold after it opens as usual.
#[derive(Default)]
struct Ending(Cell<usize>);

impl Ending {
    fn begin(&self) {
        self.0.set(self.0.get() + 1);
    }

    fn finish(&self) {
        self.0.set(self.0.get().saturating_sub(1));
    }

    fn under_way(&self) -> bool {
        self.0.get() > 0
    }
}

/// A menu that is going away.
struct End {
    /// Whom to tell: none when the component never came.
    context: Option<ComponentContext>,
    opening: Option<Rc<Opening>>,
    preview_border: Option<PreviewBorder>,
    ending: Rc<Ending>,
}

impl End {
    /// Told once the menu went, a turn later, by when a chosen action's
    /// handler has run: its `select` goes first, in the same turn, so JS
    /// always hears the choice before the dismissal. A handler running later
    /// still is told at once, after it.
    fn with(
        self,
        animator: Option<&ProtocolObject<dyn UIContextMenuInteractionAnimating>>,
        mtm: MainThreadMarker,
    ) {
        let end = Rc::new(RefCell::new(Some(self)));
        let close = move || {
            let end = MainThreadBound::new(end.clone(), mtm);
            DispatchQueue::main().exec_async(move || {
                let mtm = MainThreadMarker::new().expect("main queue");
                let Some(end) = end.into_inner(mtm).borrow_mut().take() else {
                    return;
                };
                if let Some(border) = end.preview_border {
                    border.restore();
                }
                if let Some(context) = &end.context {
                    if let Some(opening) = end.opening {
                        opening.ended.set(true);
                        if let Some(choice) = opening.chosen.take() {
                            choice.tell(context);
                        }
                    }
                    context.emit("close", JsonValue::Null);
                }
                end.ending.finish();
            });
        };
        match animator {
            Some(animator) => animator.addCompletion(&RcBlock::new(close)),
            None => close(),
        }
    }
}

impl Held {
    /// The menu of the link at `at` of `interaction`'s view, if one with a
    /// menu is there.
    fn configuration(
        interaction: &UIContextMenuInteraction,
        at: CGPoint,
        control: &EngineControl,
        mtm: MainThreadMarker,
    ) -> Option<(Rc<Self>, Retained<UIContextMenuConfiguration>)> {
        let host = interaction.view()?;
        let link = link_at(&host, at)?;
        let at = host.convertPoint_toView(at, None);
        let title = origin(&link.url).unwrap_or_default();
        let held = Rc::new(Held {
            link,
            at: (at.x as f32, at.y as f32),
            interaction: Weak::from_retained(&interaction.retain()),
            opening: Rc::default(),
            menu: RefCell::default(),
            fill: RefCell::default(),
            shown: Cell::new(false),
            stale: Cell::new(false),
            ended: Cell::new(false),
            preview_border: RefCell::default(),
        });
        if let Some(before) = HELD.replace(Some(held.clone())) {
            before.restore_border();
            // It keeps the menu, which keeps `before`.
            before.fill.take();
        }
        control.dispatch_event(
            held.link.node,
            EventKind::Menu,
            EventPayload::Map(vec![
                ("x", PayloadValue::Number(held.at.0.into())),
                ("y", PayloadValue::Number(held.at.1.into())),
            ]),
        );
        let of = held.clone();
        let actions = RcBlock::new(move |fill: NonNull<block2::DynBlock<Fill>>| {
            // SAFETY: UIKit passes a valid block, copied to outlive the
            // call.
            let fill = unsafe { fill.as_ref() }.copy();
            of.fill.replace(Some(fill));
            of.fill_in();
        });
        // SAFETY: the provider's argument is a block UIKit gives.
        let actions = unsafe { UIDeferredMenuElement::elementWithUncachedProvider(&actions, mtm) };
        let menu = menu_of(
            &title,
            &NSArray::from_retained_slice(&[actions.into_super()]),
            mtm,
        );
        let provider = RcBlock::new(move |_: NonNull<NSArray<UIMenuElement>>| {
            Retained::as_ptr(&menu).cast_mut()
        });
        // SAFETY: no identifier and no preview provider (the link is the
        // preview); the action provider's block is copied and keeps the menu
        // it returns alive.
        let configuration = unsafe {
            UIContextMenuConfiguration::configurationWithIdentifier_previewProvider_actionProvider(
                None,
                std::ptr::null_mut(),
                RcBlock::as_ptr(&provider),
                mtm,
            )
        };
        keep_item_order(&configuration);
        Some((held, configuration))
    }

    /// Shows the actions once both the system asked for them and the
    /// component with them is there.
    fn fill_in(&self) {
        let Some(menu) = self.menu.borrow().as_ref().and_then(Weak::load) else {
            return;
        };
        let Some(fill) = self.fill.take() else {
            return;
        };
        let actions = menu.menu(&self.opening).children();
        fill.call((NonNull::from(&*actions),));
    }

    /// The component with the menu's items, while it is mounted.
    fn mounted(&self) -> Option<Retained<NshContextMenu>> {
        let menu = self.menu.borrow().as_ref()?.load()?;
        menu.window().is_some().then_some(menu)
    }

    /// The menu is up: it takes the items that changed meanwhile, or closes
    /// when none come.
    fn show(self: &Rc<Self>, mtm: MainThreadMarker) {
        self.shown.set(true);
        if let Some(menu) = self.mounted() {
            if self.stale.take() {
                menu.update_soon();
            }
            return;
        }
        let held = MainThreadBound::new(Rc::downgrade(self), mtm);
        let nanos = ACTIONS_WAIT.as_nanos() as i64;
        let _ = DispatchQueue::main().after(DispatchTime::NOW.time(nanos), move || {
            let mtm = MainThreadMarker::new().expect("the main queue");
            if let Some(held) = held.into_inner(mtm).upgrade()
                && held.mounted().is_none()
            {
                held.dismiss();
            }
        });
    }

    fn dismiss(&self) {
        if self.shown.get()
            && let Some(interaction) = self.interaction.load()
        {
            interaction.dismissMenu();
        }
    }

    fn preview(&self, mtm: MainThreadMarker) -> Option<Retained<UITargetedPreview>> {
        match &self.link.lifted {
            Lifted::Lines { view, text, range } => {
                lines_preview(&*view.load()?, text, range.clone(), mtm)
            }
            Lifted::View(view) => lifted_view(&*view.load()?, &self.preview_border, mtm),
        }
    }

    fn restore_border(&self) {
        if let Some(border) = self.preview_border.take() {
            border.restore();
        }
    }

    fn end(
        &self,
        ending: &Rc<Ending>,
        animator: Option<&ProtocolObject<dyn UIContextMenuInteractionAnimating>>,
        mtm: MainThreadMarker,
    ) {
        self.shown.set(false);
        self.ended.set(true);
        self.fill.take();
        ending.begin();
        let menu = self.menu.borrow().as_ref().and_then(Weak::load);
        let end = End {
            context: menu.map(|menu| menu.ivars().context.clone()),
            opening: Some(self.opening.clone()),
            preview_border: self.preview_border.take(),
            ending: ending.clone(),
        };
        end.with(animator, mtm);
    }
}

pub(crate) struct LinkMenusIvars {
    control: EngineControl,
    held: RefCell<Option<Rc<Held>>>,
    ending: Rc<Ending>,
}

define_class!(
    /// The menus of the links in a root view or a modal: the delegate of the
    /// interaction on it.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = LinkMenusIvars]
    pub(crate) struct LinkMenus;

    unsafe impl NSObjectProtocol for LinkMenus {}

    unsafe impl UIContextMenuInteractionDelegate for LinkMenus {
        #[unsafe(method_id(contextMenuInteraction:configurationForMenuAtLocation:))]
        fn configuration_for_menu(
            &self,
            interaction: &UIContextMenuInteraction,
            location: CGPoint,
        ) -> Option<Retained<UIContextMenuConfiguration>> {
            self.configuration(interaction, location)
        }

        #[unsafe(method_id(contextMenuInteraction:configuration:highlightPreviewForItemWithIdentifier:))]
        fn highlight_preview(
            &self,
            _interaction: &UIContextMenuInteraction,
            _configuration: &UIContextMenuConfiguration,
            _identifier: &ProtocolObject<dyn NSCopying>,
        ) -> Option<Retained<UITargetedPreview>> {
            self.preview()
        }

        #[unsafe(method_id(contextMenuInteraction:configuration:dismissalPreviewForItemWithIdentifier:))]
        fn dismissal_preview(
            &self,
            _interaction: &UIContextMenuInteraction,
            _configuration: &UIContextMenuConfiguration,
            _identifier: &ProtocolObject<dyn NSCopying>,
        ) -> Option<Retained<UITargetedPreview>> {
            self.preview()
        }

        // Before iOS 16 the system asks for the previews without an item.
        #[unsafe(method_id(contextMenuInteraction:previewForHighlightingMenuWithConfiguration:))]
        fn highlighting_preview(
            &self,
            _interaction: &UIContextMenuInteraction,
            _configuration: &UIContextMenuConfiguration,
        ) -> Option<Retained<UITargetedPreview>> {
            self.preview()
        }

        #[unsafe(method_id(contextMenuInteraction:previewForDismissingMenuWithConfiguration:))]
        fn dismissing_preview(
            &self,
            _interaction: &UIContextMenuInteraction,
            _configuration: &UIContextMenuConfiguration,
        ) -> Option<Retained<UITargetedPreview>> {
            self.preview()
        }

        #[unsafe(method(contextMenuInteraction:willPerformPreviewActionForMenuWithConfiguration:animator:))]
        fn will_perform_preview_action(
            &self,
            _interaction: &UIContextMenuInteraction,
            _configuration: &UIContextMenuConfiguration,
            animator: &ProtocolObject<dyn UIContextMenuInteractionCommitAnimating>,
        ) {
            animator.setPreferredCommitStyle(UIContextMenuInteractionCommitStyle::Dismiss);
        }

        #[unsafe(method(contextMenuInteraction:willDisplayMenuForConfiguration:animator:))]
        fn will_display(
            &self,
            _interaction: &UIContextMenuInteraction,
            _configuration: &UIContextMenuConfiguration,
            _animator: Option<&ProtocolObject<dyn UIContextMenuInteractionAnimating>>,
        ) {
            if let Some(held) = &*self.ivars().held.borrow() {
                held.show(self.mtm());
            }
        }

        #[unsafe(method(contextMenuInteraction:willEndForConfiguration:animator:))]
        fn will_end(
            &self,
            _interaction: &UIContextMenuInteraction,
            _configuration: &UIContextMenuConfiguration,
            animator: Option<&ProtocolObject<dyn UIContextMenuInteractionAnimating>>,
        ) {
            if let Some(held) = self.ivars().held.take() {
                held.end(&self.ivars().ending, animator, self.mtm());
            }
        }
    }
);

impl LinkMenus {
    /// Opens the menus of the links in `root`, while it is kept.
    pub(crate) fn attach(
        root: &UIView,
        control: EngineControl,
        mtm: MainThreadMarker,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(LinkMenusIvars {
            control,
            held: RefCell::default(),
            ending: Rc::default(),
        });
        // SAFETY: NSObject's designated initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        let interaction = UIContextMenuInteraction::initWithDelegate(
            UIContextMenuInteraction::alloc(mtm),
            ProtocolObject::from_ref(&*this),
        );
        // SAFETY: UIView's `addInteraction:` with a UIInteraction; the view
        // keeps it, the interaction keeps its delegate weakly.
        let () = unsafe { msg_send![root, addInteraction: &*interaction] };
        this
    }

    fn configuration(
        &self,
        interaction: &UIContextMenuInteraction,
        location: CGPoint,
    ) -> Option<Retained<UIContextMenuConfiguration>> {
        let ivars = self.ivars();
        if ivars.ending.under_way() {
            return None;
        }
        // A `ContextMenu` around the link opens its menu.
        let host = interaction.view()?;
        let link = link_at(&host, location)?;
        let answered = HELD.with_borrow(|held| {
            held.as_ref().is_some_and(|held| {
                held.link.node == link.node
                    && !held.ended.get()
                    && held
                        .interaction
                        .load()
                        .is_some_and(|other| !std::ptr::eq(&*other, interaction))
            })
        });
        if answered {
            return None;
        }
        let (held, configuration) =
            Held::configuration(interaction, location, &ivars.control, self.mtm())?;
        ivars.held.replace(Some(held));
        Some(configuration)
    }

    fn preview(&self) -> Option<Retained<UITargetedPreview>> {
        self.ivars().held.borrow().as_ref()?.preview(self.mtm())
    }
}

impl Opening {
    /// The user chose: told now when the dismissal was, else with it.
    fn choose(&self, choice: Choice, context: &ComponentContext) {
        if self.ended.get() {
            choice.tell(context);
        } else {
            self.chosen.replace(Some(choice));
        }
    }
}

impl NshContextMenu {
    fn new(mtm: MainThreadMarker, context: ComponentContext) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars {
            entries: RefCell::default(),
            title: RefCell::default(),
            disabled: Cell::new(false),
            links: Cell::new(false),
            at: Cell::new(None),
            held: RefCell::default(),
            previews: Cell::new(false),
            shown: Cell::new(false),
            stale: Cell::new(false),
            ending: Rc::default(),
            context,
            interaction: RefCell::default(),
            trigger: RefCell::default(),
            preview_border: RefCell::default(),
            opening: RefCell::default(),
            active_preview: RefCell::default(),
            refresh: PreviewRefresh::default(),
        });
        // SAFETY: UIView's designated initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.setUserInteractionEnabled(false);
        this
    }

    /// The view the interaction goes on: the one around the component's
    /// container and its preview (`ContextMenu`'s wrapper), which holds the
    /// trigger; and the wrapper.
    fn host(&self) -> Option<(Retained<UIView>, Retained<UIView>)> {
        let container = self.superview()?;
        let wrapper = container.superview()?;
        let host = wrapper.superview()?;
        Some((host, wrapper))
    }

    /// The view holding the app's off-screen preview beside the component's
    /// container, and the menu's wrapper that owns both.
    fn preview_holder_and_wrapper(&self) -> (Option<Retained<UIView>>, Option<Retained<UIView>>) {
        let Some(container) = self.superview() else {
            return (None, None);
        };
        let Some(wrapper) = container.superview() else {
            return (None, None);
        };
        let holder = wrapper
            .subviews()
            .iter()
            .find(|view| !std::ptr::eq::<UIView>(&**view, &*container));
        (holder, Some(wrapper))
    }

    /// The view holding the app's off-screen preview beside the component's
    /// container.
    fn preview_holder(&self) -> Option<Retained<UIView>> {
        self.preview_holder_and_wrapper().0
    }

    /// The app's preview, laid out out of sight beside the component's
    /// container: the holder's content.
    fn preview_view(&self) -> Option<Retained<UIView>> {
        let holder = self.preview_holder()?;
        let preview = holder.subviews().firstObject()?;
        let size = preview.bounds().size;
        (preview.window().is_some() && size.width >= 1.0 && size.height >= 1.0).then_some(preview)
    }

    /// Snapshots the app's preview into a `UIViewController` and registers it
    /// so later content, size, or image updates redraw it while it stays up.
    fn build_preview(&self, mtm: MainThreadMarker) -> Option<Retained<UIViewController>> {
        self.clear_active_preview();
        let preview = self.preview_view()?;
        let (controller, image_view, size) = make_preview(&preview, mtm)?;
        self.start_active_preview(&controller, &image_view, size);
        Some(controller)
    }

    fn start_active_preview(
        &self,
        controller: &UIViewController,
        image_view: &UIView,
        size: CGSize,
    ) {
        let generation = self.ivars().refresh.activate();
        self.ivars().active_preview.replace(Some(ActivePreview {
            controller: Weak::from_retained(&controller.retain()),
            image_view: Weak::from_retained(&image_view.retain()),
            size: Cell::new(size),
            generation,
        }));
        register_active(self);
    }

    fn clear_active_preview(&self) {
        self.ivars().refresh.clear();
        self.ivars().active_preview.replace(None);
        unregister_active(self);
    }

    fn load_active_preview(
        &self,
    ) -> Option<(Retained<UIViewController>, Retained<UIView>, CGSize, u64)> {
        let (controller, image_view, size, generation) = {
            let active = self.ivars().active_preview.borrow();
            let active = active.as_ref()?;
            if !self.ivars().refresh.is_current(active.generation) {
                return None;
            }
            (
                active.controller.clone(),
                active.image_view.clone(),
                active.size.get(),
                active.generation,
            )
        };
        Some((controller.load()?, image_view.load()?, size, generation))
    }

    fn has_live_preview(&self) -> bool {
        let live = self.load_active_preview().is_some();
        if !live && self.ivars().refresh.is_active() {
            self.clear_active_preview();
        }
        live
    }

    fn schedule_refresh(&self, schedule: RefreshSchedule) {
        let this = MainThreadBound::new(Weak::from_retained(&self.retain()), self.mtm());
        if schedule.delay.is_zero() {
            DispatchQueue::main().exec_async(move || {
                let mtm = MainThreadMarker::new().expect("the main queue");
                if let Some(menu) = this.into_inner(mtm).load() {
                    menu.refresh_now(schedule.generation, schedule.token);
                }
            });
            return;
        }
        let nanos = schedule.delay.as_nanos().min(i64::MAX as u128) as i64;
        let when = DispatchTime::NOW.time(nanos);
        if DispatchQueue::main()
            .after(when, move || {
                let mtm = MainThreadMarker::new().expect("the main queue");
                if let Some(menu) = this.into_inner(mtm).load() {
                    menu.refresh_now(schedule.generation, schedule.token);
                }
            })
            .is_err()
        {
            let this = MainThreadBound::new(Weak::from_retained(&self.retain()), self.mtm());
            DispatchQueue::main().exec_async(move || {
                let mtm = MainThreadMarker::new().expect("the main queue");
                if let Some(menu) = this.into_inner(mtm).load() {
                    menu.refresh_now(schedule.generation, schedule.token);
                }
            });
        }
    }

    fn refresh_now(&self, generation: u64, token: u64) {
        let ivars = self.ivars();
        if !ivars.refresh.begin(generation, token, Instant::now()) {
            return;
        }
        let Some((controller, image_view, prev_size, _)) = self
            .load_active_preview()
            .filter(|(_, _, _, g)| *g == generation)
        else {
            if ivars.refresh.is_current(generation) {
                self.clear_active_preview();
            }
            return;
        };
        // Keep no RefCell borrowed across UIKit layout, snapshotting, or
        // preferredContentSize updates.
        if let Some(preview) = self.preview_view()
            && let Some((image, size)) = snapshot(&preview)
        {
            if !ivars.refresh.is_current(generation) {
                return;
            }
            // SAFETY: `image_view` is the UIImageView created in `make_preview`
            // and `image` is a valid UIImage, both used on the main thread.
            let () = unsafe { msg_send![&*image_view, setImage: &*image] };
            if image_view.superview().is_none() {
                image_view.setFrame(CGRect::new(CGPoint::ZERO, size));
            }
            if size != prev_size {
                if let Some(active) = ivars.active_preview.borrow().as_ref()
                    && active.generation == generation
                {
                    active.size.set(size);
                }
                controller.setPreferredContentSize(size);
            }
            ivars.refresh.note_drawn(generation, Instant::now());
        }
        if let Some(next) = ivars.refresh.take_schedule(Instant::now()) {
            self.schedule_refresh(next);
        }
    }

    /// Puts the interaction on the view around the trigger, moving it there
    /// from where it was.
    fn attach(&self) {
        if self.ivars().links.get() {
            return;
        }
        let Some((host, _)) = self.host() else { return };
        let ivars = self.ivars();
        let on_host = ivars
            .interaction
            .borrow()
            .as_ref()
            .and_then(|(_, view)| view.load())
            .is_some_and(|view| std::ptr::eq::<UIView>(&*view, &*host));
        if on_host {
            return;
        }
        self.detach();
        let mtm = self.mtm();
        let interaction = UIContextMenuInteraction::initWithDelegate(
            UIContextMenuInteraction::alloc(mtm),
            ProtocolObject::from_ref(self),
        );
        // SAFETY: UIView's `addInteraction:` with a UIInteraction; the view
        // keeps it, the interaction keeps its delegate weakly.
        let () = unsafe { msg_send![&*host, addInteraction: &*interaction] };
        ivars
            .interaction
            .replace(Some((interaction, Weak::from_retained(&host))));
    }

    fn detach(&self) {
        // Its view went with the link's menu up.
        if let Some(held) = self.held() {
            held.dismiss();
        }
        if let Some(held) = &*self.ivars().held.borrow() {
            held.restore_border();
        }
        self.clear_active_preview();
        self.restore_preview_border();
        if let Some((interaction, view)) = self.ivars().interaction.take()
            && let Some(view) = view.load()
        {
            // SAFETY: UIView's `removeInteraction:` with one it holds.
            let () = unsafe { msg_send![&*view, removeInteraction: &*interaction] };
        }
    }

    fn restore_preview_border(&self) {
        if let Some(border) = self.ivars().preview_border.take() {
            border.restore();
        }
    }

    /// The menu about the trigger at `location` (in the interaction's view),
    /// none when the menu is disabled or empty, the last one is still going
    /// away, or nothing is there.
    fn configuration(
        &self,
        interaction: &UIContextMenuInteraction,
        location: CGPoint,
    ) -> Option<Retained<UIContextMenuConfiguration>> {
        let ivars = self.ivars();
        if ivars.ending.under_way() {
            return None;
        }
        // A link in the trigger with a menu of its own shows that one.
        let link = Held::configuration(interaction, location, ivars.context.control(), self.mtm());
        if let Some((held, configuration)) = link {
            ivars.held.replace(Some(held));
            return Some(configuration);
        }
        if let Some(held) = ivars.held.take() {
            held.restore_border();
        }
        if ivars.disabled.get() || ivars.entries.borrow().is_empty() {
            return None;
        }
        let host = interaction.view()?;
        let (_, wrapper) = self.host()?;
        let trigger = drawn(trigger_at(&host, &wrapper, location)?);
        self.clear_active_preview();
        self.restore_preview_border();
        ivars.trigger.replace(Some(Weak::from_retained(&trigger)));
        let mtm = self.mtm();
        let opening = Rc::new(Opening::default());
        ivars.opening.replace(Some(opening.clone()));
        ivars.stale.set(false);
        let menu = self.menu(&opening);
        // The menu is made now, from the items mounted beforehand; the
        // system's suggested elements are left out, as the app's menu is
        // all it shows.
        let provider = RcBlock::new(move |_: NonNull<NSArray<UIMenuElement>>| {
            Retained::as_ptr(&menu).cast_mut()
        });
        // The app's preview, asked for once the finger held long enough
        // (it is made when the finger went down): a picture of it, as it
        // is then. None (the trigger lifts) when it is not laid out yet.
        let this = Weak::from_retained(&self.retain());
        let content = ivars.previews.get().then(|| {
            RcBlock::new(move || -> *mut UIViewController {
                let picture = this.load().and_then(|menu| menu.build_preview(mtm));
                // A block returns its object autoreleased.
                picture.map_or(std::ptr::null_mut(), Retained::autorelease_return)
            })
        });
        // SAFETY: no identifier (the system makes one), a preview provider
        // block (or none: the trigger is the preview, `preview`) and an
        // action provider block, both copied by the configuration; the
        // menu the action provider returns is kept alive by its block, and
        // the system retains it.
        let configuration = unsafe {
            UIContextMenuConfiguration::configurationWithIdentifier_previewProvider_actionProvider(
                None,
                content
                    .as_ref()
                    .map_or(std::ptr::null_mut(), RcBlock::as_ptr),
                RcBlock::as_ptr(&provider),
                mtm,
            )
        };
        keep_item_order(&configuration);
        Some(configuration)
    }

    /// The menu of the items for `opening`.
    fn menu(&self, opening: &Rc<Opening>) -> Retained<UIMenu> {
        let ivars = self.ivars();
        let mtm = self.mtm();
        let choose: Choose = {
            let (opening, context) = (opening.clone(), ivars.context.clone());
            let this = Weak::from_retained(&self.retain());
            Rc::new(move |chosen: Chosen| {
                if !chosen.stays_open {
                    return opening.choose(Choice::Action(chosen), &context);
                }
                let single = chosen.single;
                chosen.tell(&context);
                // UIKit moves a single-selection menu's check itself: made
                // again, on the main queue's next turn, the menu shows the
                // app's.
                if single && let Some(this) = this.load() {
                    this.update_soon();
                }
            })
        };
        whole_menu(&ivars.title.borrow(), &ivars.entries.borrow(), &choose, mtm)
    }

    /// New items or a new title: an open menu shows them; without items it
    /// closes.
    fn update_shown(&self) {
        let ivars = self.ivars();
        if ivars.links.get() {
            let Some(held) = self.held() else { return };
            if !held.shown.get() {
                held.stale.set(true);
                return;
            }
            if ivars.entries.borrow().is_empty() {
                held.dismiss();
            } else if let Some(interaction) = held.interaction.load() {
                update_open(&interaction, &self.menu(&held.opening));
            }
            return;
        }
        if !ivars.shown.get() {
            ivars.stale.set(true);
            return;
        }
        let opening = ivars.opening.borrow().clone();
        let interaction = ivars.interaction.borrow().as_ref().map(|(i, _)| i.clone());
        let (Some(opening), Some(interaction)) = (opening, interaction) else {
            return;
        };
        if ivars.entries.borrow().is_empty() {
            self.clear_active_preview();
            interaction.dismissMenu();
        } else {
            update_open(&interaction, &self.menu(&opening));
        }
    }

    /// The held link whose menu's items these are.
    fn held(&self) -> Option<Rc<Held>> {
        HELD.with_borrow(|held| {
            let held = held.as_ref()?;
            let menu = held.menu.borrow().as_ref()?.load()?;
            std::ptr::eq::<Self>(&*menu, self).then(|| held.clone())
        })
    }

    /// Gives the menu of the link held at `at` these items (`links`).
    fn give_held(&self) {
        let ivars = self.ivars();
        if !ivars.links.get() || ivars.entries.borrow().is_empty() {
            return;
        }
        let held = HELD.with_borrow(|held| held.clone());
        if let Some(held) = held
            && ivars.at.get() == Some(held.at)
            && held.mounted().is_none()
        {
            // Too late: the menu went before its items were there.
            if held.ended.get() {
                return ivars.context.emit("close", JsonValue::Null);
            }
            let menu = Weak::from_retained(&self.retain());
            let again = held.menu.replace(Some(menu)).is_some();
            if held.fill.borrow().is_some() {
                held.fill_in();
            } else if again {
                self.update_shown();
            }
        }
    }

    /// [`Self::update_shown`] on the main queue's next turn.
    fn update_soon(&self) {
        let this = MainThreadBound::new(Weak::from_retained(&self.retain()), self.mtm());
        DispatchQueue::main().exec_async(move || {
            let mtm = MainThreadMarker::new().expect("the main queue");
            if let Some(menu) = this.into_inner(mtm).load() {
                menu.update_shown();
            }
        });
    }

    /// The trigger as the system lifts it: itself, clipped to its outline
    /// (each corner as drawn), on the system's platter behind what it
    /// leaves transparent.
    fn preview(&self) -> Option<Retained<UITargetedPreview>> {
        let ivars = self.ivars();
        if let Some(held) = &*ivars.held.borrow() {
            return held.preview(self.mtm());
        }
        let trigger = ivars.trigger.borrow().as_ref()?.load()?;
        lifted_view(&trigger, &ivars.preview_border, self.mtm())
    }
}

/// `view` as the system lifts it: itself, clipped to its outline, its border
/// drawn on what is lifted (`border` puts it back).
fn lifted_view(
    view: &UIView,
    border: &RefCell<Option<PreviewBorder>>,
    mtm: MainThreadMarker,
) -> Option<Retained<UITargetedPreview>> {
    view.window()?;
    if !border.borrow().as_ref().is_some_and(|b| b.matches(view)) {
        if let Some(old) = border.take() {
            old.restore();
        }
        border.replace(PreviewBorder::take(view));
    }
    let parameters = UIPreviewParameters::new(mtm);
    parameters.setVisiblePath(Some(&crate::decor::outline(view)));
    Some(UITargetedPreview::initWithView_parameters(
        UITargetedPreview::alloc(mtm),
        view,
        &parameters,
    ))
}

/// `range` of `text` as the system lifts it: its lines, while `view` still
/// shows that text.
fn lines_preview(
    view: &TextView,
    text: &std::sync::Weak<AttributedText>,
    range: std::ops::Range<usize>,
    mtm: MainThreadMarker,
) -> Option<Retained<UITargetedPreview>> {
    view.window()?;
    if !std::ptr::eq(Arc::as_ptr(&view.attributed()?), text.as_ptr()) {
        return None;
    }
    let path = UIBezierPath::bezierPath();
    for (rect, ..) in view.range_rects(range.start, range.end) {
        if rect.size.width <= 0.0 || rect.size.height <= 0.0 {
            continue;
        }
        let line = CGRect::new(
            CGPoint::new(rect.origin.x - 0.5, rect.origin.y - 1.0),
            CGSize::new(rect.size.width + 1.0, rect.size.height + 2.0),
        );
        let radius = 4.0_f64.min(line.size.width.min(line.size.height) / 2.0);
        path.appendPath(&UIBezierPath::bezierPathWithRoundedRect_cornerRadius(
            line, radius,
        ));
    }
    if path.isEmpty() {
        return None;
    }
    let parameters = UIPreviewParameters::new(mtm);
    parameters.setVisiblePath(Some(&path));
    Some(UITargetedPreview::initWithView_parameters(
        UITargetedPreview::alloc(mtm),
        view,
        &parameters,
    ))
}

/// Where a link's menu says it goes: `url`'s scheme, host and port, without
/// `user:password@`. None for a URL without a host.
fn origin(url: &str) -> Option<String> {
    let (head, _) = nsh_core::open_url::hint_url(url, 128)?;
    let (scheme, authority) = head.split_once("//")?;
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    (!host.is_empty()).then(|| format!("{scheme}//{host}"))
}

/// The link whose menu opens at `at` (in `scope`'s coordinates).
fn link_at(scope: &UIView, at: CGPoint) -> Option<Link> {
    link_around(scope, at).and_then(|(link, opens)| opens.then_some(link))
}

/// The link with a menu around `at` (in `scope`'s coordinates), and whether
/// that menu opens there: not where a `ContextMenu` is closer to the finger,
/// or a view that the finger's hold is a long press of. A pointer's secondary
/// click is no hold.
fn link_around(scope: &UIView, at: CGPoint) -> Option<(Link, bool)> {
    let mut opens = true;
    let mut next = scope.hitTest_withEvent(at, None);
    while let Some(view) = next {
        let link = if let Some(text) = view.downcast_ref::<TextView>() {
            let at = scope.convertPoint_toView(at, Some(text));
            text.menu_link_at(at).map(|(span, url, of)| Link {
                node: span.node,
                url,
                lifted: Lifted::Lines {
                    view: Weak::from_retained(&text.retain()),
                    text: Arc::downgrade(&of),
                    range: span.start as usize..span.end as usize,
                },
            })
        } else {
            let href = view.downcast_ref::<NshView>().and_then(NshView::menu_href);
            href.map(|url| Link {
                // Every view's tag is its node.
                node: view.tag() as NodeId,
                url,
                lifted: Lifted::View(Weak::from_retained(&drawn(view.clone()))),
            })
        };
        if let Some(link) = link {
            return Some((link, opens));
        }
        let drawn_menu = view
            .downcast_ref::<NshView>()
            .is_some_and(NshView::is_menu_trigger);
        opens &= !(drawn_menu || opens_a_menu(&view) || crate::press::holds(&view));
        next = view.superview();
    }
    None
}

/// Whether a finger held on `view` opens a `ContextMenu` now: one enabled,
/// with items.
fn opens_a_menu(view: &UIView) -> bool {
    view.interactions().iter().any(|interaction| {
        let Ok(interaction) = interaction.downcast::<UIContextMenuInteraction>() else {
            return false;
        };
        let Some(delegate) = interaction.delegate() else {
            return false;
        };
        let object: &objc2::runtime::AnyObject = ProtocolObject::as_ref(&*delegate);
        object.downcast_ref::<NshContextMenu>().is_some_and(|menu| {
            let ivars = menu.ivars();
            !ivars.disabled.get() && !ivars.entries.borrow().is_empty()
        })
    })
}

/// Whether `at` (in `area`'s coordinates) is in a link with a menu. A finger
/// held there opens it, or is for something closer in the link: it selects
/// nothing.
pub(crate) fn in_link_menu(area: &UIView, at: CGPoint) -> bool {
    link_around(area, at).is_some()
}

/// Draws `view` at its current bounds into a `UIImage`, returning the image
/// and its size in points.
fn snapshot(view: &UIView) -> Option<(Retained<objc2::runtime::AnyObject>, CGSize)> {
    view.layoutIfNeeded();
    let bounds = view.bounds();
    if bounds.size.width < 1.0 || bounds.size.height < 1.0 {
        return None;
    }
    // SAFETY: UIGraphicsImageRenderer draws on the main thread; the block runs
    // synchronously inside `imageWithActions:`.
    let image: Option<Retained<objc2::runtime::AnyObject>> = unsafe {
        let renderer_class = objc2::runtime::AnyClass::get(c"UIGraphicsImageRenderer")?;
        let renderer: Retained<objc2::runtime::AnyObject> =
            msg_send![msg_send![renderer_class, alloc], initWithBounds: bounds];
        let source = view.retain();
        let draw = RcBlock::new(move |_context: *mut objc2::runtime::AnyObject| {
            let _: bool =
                msg_send![&*source, drawViewHierarchyInRect: bounds, afterScreenUpdates: true];
        });
        msg_send![&*renderer, imageWithActions: &*draw]
    };
    Some((image?, bounds.size))
}

/// A controller showing a picture of `view` at its size: what the system
/// lifts beside the menu, together with its image view and initial size.
fn make_preview(
    view: &UIView,
    mtm: MainThreadMarker,
) -> Option<(Retained<UIViewController>, Retained<UIView>, CGSize)> {
    let (image, size) = snapshot(view)?;
    // SAFETY: UIImageView is initialized on the main thread with a valid UIImage.
    let shown: Retained<UIView> = unsafe {
        let image_view_class = objc2::runtime::AnyClass::get(c"UIImageView")?;
        msg_send![msg_send![image_view_class, alloc], initWithImage: &*image]
    };
    let controller = UIViewController::new(mtm);
    shown.setFrame(CGRect::new(CGPoint::ZERO, size));
    controller.setView(Some(&shown));
    controller.setPreferredContentSize(size);
    Some((controller, shown, size))
}

fn register_active(menu: &NshContextMenu) {
    ACTIVE_PREVIEWS.with(|slot| {
        let mut list = slot.borrow_mut();
        let mut present = false;
        list.retain(|weak| match weak.load() {
            Some(existing) if std::ptr::eq::<NshContextMenu>(&*existing, menu) => {
                present = true;
                true
            }
            Some(_) => true,
            None => false,
        });
        if !present {
            list.push(Weak::from_retained(&menu.retain()));
        }
    });
}

fn unregister_active(menu: &NshContextMenu) {
    ACTIVE_PREVIEWS.with(|slot| {
        slot.borrow_mut().retain(|weak| {
            weak.load()
                .is_some_and(|existing| !std::ptr::eq::<NshContextMenu>(&*existing, menu))
        });
    });
}

fn active_menus() -> Vec<Retained<NshContextMenu>> {
    ACTIVE_PREVIEWS.with(|slot| {
        let mut list = slot.borrow_mut();
        if list.is_empty() {
            return Vec::new();
        }
        let mut menus = Vec::with_capacity(list.len());
        list.retain(|weak| {
            if let Some(menu) = weak.load() {
                menus.push(menu);
                true
            } else {
                false
            }
        });
        menus
    })
}

/// Returns whether any context menu currently holds a live custom preview,
/// pruning entries whose controller UIKit already released.
pub(crate) fn has_active_preview() -> bool {
    let mut any = false;
    for menu in active_menus() {
        if menu.has_live_preview() {
            any = true;
        }
    }
    any
}

struct ActivePreviewEntry {
    menu: Retained<NshContextMenu>,
    holder: Option<Retained<UIView>>,
    wrapper: Option<Retained<UIView>>,
}

impl ActivePreviewEntry {
    fn contains_view(&self, view: &UIView) -> bool {
        self.holder
            .as_deref()
            .is_some_and(|holder| view.isDescendantOfView(holder))
    }

    fn owns_view(&self, view: &UIView) -> bool {
        if let Some(holder) = self.holder.as_deref() {
            return view.isDescendantOfView(holder);
        }
        // If the holder was transiently unmounted while the preview is still
        // up, match an insert back into the menu's wrapper so a remounted
        // holder refreshes once laid out.
        self.wrapper
            .as_deref()
            .is_some_and(|wrapper| std::ptr::eq::<UIView>(wrapper, view))
    }
}

/// Live custom context menu previews and their holders, captured once per
/// batch or frame so per-item checks only run `isDescendantOfView`.
pub(crate) struct ActivePreviews {
    entries: Vec<ActivePreviewEntry>,
}

/// Captures all currently live custom previews once, pruning entries whose
/// controller UIKit already released. Returns `None` with no allocation when
/// no custom preview is active.
#[inline]
pub(crate) fn active_previews() -> Option<ActivePreviews> {
    if ACTIVE_PREVIEWS.with(|slot| slot.borrow().is_empty()) {
        return None;
    }
    capture_active_previews()
}

#[cold]
fn capture_active_previews() -> Option<ActivePreviews> {
    let menus = active_menus();
    if menus.is_empty() {
        return None;
    }
    let mut entries = Vec::with_capacity(menus.len());
    for menu in menus {
        if menu.has_live_preview() {
            let (holder, wrapper) = menu.preview_holder_and_wrapper();
            entries.push(ActivePreviewEntry {
                menu,
                holder,
                wrapper,
            });
        }
    }
    (!entries.is_empty()).then_some(ActivePreviews { entries })
}

impl ActivePreviews {
    pub(crate) fn has_live(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.menu.has_live_preview())
    }

    pub(crate) fn contains_view(&self, view: &UIView) -> bool {
        self.entries.iter().any(|entry| entry.contains_view(view))
    }

    pub(crate) fn mark_view_dirty(&self, view: &UIView) {
        for entry in &self.entries {
            if entry.menu.ivars().refresh.is_dirty() {
                continue;
            }
            if entry.owns_view(view) {
                entry.menu.ivars().refresh.mark_dirty();
            }
        }
    }

    pub(crate) fn mark_contained_dirty(&self, view: &UIView) -> bool {
        let mut inside = false;
        for entry in &self.entries {
            if entry.contains_view(view) {
                inside = true;
                if !entry.menu.ivars().refresh.is_dirty() {
                    entry.menu.ivars().refresh.mark_dirty();
                }
            }
        }
        inside
    }

    pub(crate) fn mark_all_dirty(&self) {
        for entry in &self.entries {
            if !entry.menu.ivars().refresh.is_dirty() {
                entry.menu.ivars().refresh.mark_dirty();
            }
        }
    }

    /// Marks any live preview owning `view` dirty unless a settle redraw is
    /// already due within [`REFRESH_MIN_INTERVAL`], in which case that settle
    /// pass captures the completed removal without adding an extra draw.
    pub(crate) fn mark_view_removed(&self, view: &UIView) {
        let soon = Instant::now() + REFRESH_MIN_INTERVAL;
        for entry in &self.entries {
            let refresh = &entry.menu.ivars().refresh;
            if refresh.is_dirty() || refresh.settle_at.get().is_some_and(|target| target <= soon) {
                continue;
            }
            if entry.owns_view(view) {
                refresh.mark_dirty();
            }
        }
    }

    /// Records that a finite UIKit / Core Animation animation started inside
    /// any live preview owning `view` will finish after `delay`, ensuring one
    /// follow-up redraw lands on its end state.
    pub(crate) fn mark_view_settled_after(&self, view: &UIView, delay: Duration) {
        let target = Instant::now() + delay;
        for entry in &self.entries {
            if entry
                .menu
                .ivars()
                .refresh
                .settle_at
                .get()
                .is_some_and(|existing| existing >= target)
            {
                continue;
            }
            if entry.owns_view(view) {
                entry.menu.ivars().refresh.note_settle_at(target);
            }
        }
    }

    pub(crate) fn flush(&self) {
        let now = Instant::now();
        for entry in &self.entries {
            if entry.menu.has_live_preview()
                && let Some(schedule) = entry.menu.ivars().refresh.take_schedule(now)
            {
                entry.menu.schedule_refresh(schedule);
            }
        }
    }
}

/// The trigger at `location` in `host`: its topmost subview there, other
/// than the component's wrapper.
fn trigger_at(host: &UIView, wrapper: &UIView, location: CGPoint) -> Option<Retained<UIView>> {
    let views: Vec<Retained<UIView>> = host.subviews().iter().collect();
    views.into_iter().rev().find(|view| {
        !std::ptr::eq::<UIView>(&**view, wrapper)
            && !view.isHidden()
            && contains(view.frame(), location)
    })
}

/// What `view` draws: through the views that draw nothing of their own
/// and only hold one subview, as the holder a TSX slot's element is put
/// in does. Such a view shows exactly what its subview draws (it clips
/// nothing, is opaque and untransformed), so the lift and its outline
/// follow the app's element, its corners and size included, not a plain
/// rectangle around it.
fn drawn(mut view: Retained<UIView>) -> Retained<UIView> {
    loop {
        let subviews = view.subviews();
        let ([only], layer) = (&subviews.to_vec()[..], view.layer()) else {
            return view;
        };
        // SAFETY: a snapshot of the sublayers and whether the layer has
        // contents, read on the main thread; neither is kept.
        let (sublayers, contents) = unsafe {
            (
                layer.sublayers().map_or(0, |s| s.count()),
                layer.contents().is_some(),
            )
        };
        let plain = sublayers == 1
            && !contents
            && layer.mask().is_none()
            && !layer.masksToBounds()
            && layer.cornerRadius() == 0.0
            && layer.borderWidth() == 0.0
            && layer.shadowOpacity() == 0.0
            && layer.opacity() == 1.0
            && layer.transform().is_identity()
            && layer
                .backgroundColor()
                .is_none_or(|c| objc2_core_graphics::CGColor::alpha(Some(&c)) == 0.0);
        if !plain || only.isHidden() {
            return view;
        }
        view = only.clone();
    }
}

fn contains(frame: objc2_core_foundation::CGRect, p: CGPoint) -> bool {
    p.x >= frame.origin.x
        && p.y >= frame.origin.y
        && p.x < frame.origin.x + frame.size.width
        && p.y < frame.origin.y + frame.size.height
}

struct SystemContextMenu {
    view: Retained<NshContextMenu>,
}

impl NativeComponent for SystemContextMenu {
    fn view(&self) -> &UIView {
        &self.view
    }

    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>) {
        let ivars = self.view.ivars();
        match name {
            "items" => {
                let entries = parse_items(value.and_then(JsonValue::as_array).map_or(&[], |v| v));
                if entries != *ivars.entries.borrow() {
                    ivars.entries.replace(entries);
                    self.view.update_shown();
                }
                self.view.give_held();
            }
            "title" => {
                ivars.title.replace(
                    value
                        .and_then(JsonValue::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                );
                self.view.update_shown();
            }
            "preview" => {
                let enabled = value.and_then(JsonValue::as_bool).unwrap_or(false);
                ivars.previews.set(enabled);
                if !enabled {
                    self.view.clear_active_preview();
                }
            }
            "disabled" => {
                ivars
                    .disabled
                    .set(value.and_then(JsonValue::as_bool).unwrap_or(false));
            }
            "links" => {
                ivars
                    .links
                    .set(value.and_then(JsonValue::as_bool).unwrap_or(false));
                self.view.detach();
                self.view.give_held();
            }
            "at" => {
                let side = |name| Some(value?.get(name)?.as_f64()? as f32);
                ivars.at.set(side("x").zip(side("y")));
                self.view.give_held();
            }
            // The app closing it; the system has no way to open one.
            "open" if value.and_then(JsonValue::as_bool) == Some(false) && ivars.shown.get() => {
                if let Some((interaction, _)) = &*ivars.interaction.borrow() {
                    self.view.clear_active_preview();
                    interaction.dismissMenu();
                }
            }
            _ => {}
        }
    }
}

/// Makes the component of each `ContextMenu` given `items`
/// (`nsh_core::platform::CONTEXT_MENU_COMPONENT`), which every surface has
/// (`Components::default`).
pub(crate) fn factory() -> ComponentFactory {
    Rc::new(|context: ComponentContext| {
        let mtm = MainThreadMarker::new().expect("the context menu is made on the main thread");
        Box::new(SystemContextMenu {
            view: NshContextMenu::new(mtm, context),
        }) as Box<dyn NativeComponent>
    })
}

#[cfg(test)]
pub(crate) fn test_build_preview(
    container: &UIView,
    mtm: MainThreadMarker,
) -> Option<Retained<UIViewController>> {
    let menu = container
        .subviews()
        .firstObject()?
        .downcast::<NshContextMenu>()
        .ok()?;
    menu.build_preview(mtm)
}

#[cfg(test)]
pub(crate) fn test_refresh_state(container: &UIView) -> Option<(bool, bool, u64)> {
    let menu = container
        .subviews()
        .firstObject()?
        .downcast::<NshContextMenu>()
        .ok()?;
    let refresh = &menu.ivars().refresh;
    Some((
        refresh.is_dirty(),
        refresh.is_queued(),
        refresh.generation.get(),
    ))
}

#[cfg(test)]
pub(crate) fn test_refresh_now(container: &UIView, generation: u64) {
    if let Some(menu) = container
        .subviews()
        .firstObject()
        .and_then(|v| v.downcast::<NshContextMenu>().ok())
    {
        let token = menu.ivars().refresh.token.get();
        menu.refresh_now(generation, token);
    }
}

#[cfg(test)]
pub(crate) fn test_has_pending_settle(container: &UIView) -> bool {
    container
        .subviews()
        .firstObject()
        .and_then(|v| v.downcast::<NshContextMenu>().ok())
        .is_some_and(|menu| menu.ivars().refresh.settle_at.get().is_some())
}

#[cfg(test)]
pub(crate) fn test_clear_active_preview(container: &UIView) {
    if let Some(menu) = container
        .subviews()
        .firstObject()
        .and_then(|v| v.downcast::<NshContextMenu>().ok())
    {
        menu.clear_active_preview();
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use objc2_core_foundation::{CGPoint, CGRect, CGSize};

    use super::{
        Ending, PreviewRefresh, REFRESH_MIN_INTERVAL, SETTLE_SLACK, animation_settle_delay,
        contains, origin,
    };

    #[test]
    fn a_links_title_is_its_origin_without_credentials() {
        assert_eq!(
            origin("https://user:secret@example.com:8443/guide?token=1#top").as_deref(),
            Some("https://example.com:8443")
        );
        assert_eq!(origin("mailto:ada@example.com"), None);
        assert_eq!(origin("#top"), None);
    }

    #[test]
    fn no_menu_opens_until_every_dismissal_finished() {
        let ending = Ending::default();
        assert!(!ending.under_way());
        // A hold during the first menu's dismissal animation.
        ending.begin();
        assert!(ending.under_way());
        // Two dismissals overlapping: the first finishing is not enough.
        ending.begin();
        ending.finish();
        assert!(ending.under_way());
        ending.finish();
        assert!(!ending.under_way());
        // A stray finish never leaves it stuck.
        ending.finish();
        assert!(!ending.under_way());
    }

    #[test]
    fn a_frame_holds_its_start_but_not_its_end() {
        let frame = CGRect::new(CGPoint::new(10.0, 20.0), CGSize::new(100.0, 40.0));
        assert!(contains(frame, CGPoint::new(10.0, 20.0)));
        assert!(contains(frame, CGPoint::new(109.0, 59.0)));
        assert!(!contains(frame, CGPoint::new(110.0, 30.0)));
        assert!(!contains(frame, CGPoint::new(50.0, 19.0)));
    }

    #[test]
    fn preview_refresh_coalesces_changes_into_one_pass() {
        let t0 = Instant::now();
        let refresh = PreviewRefresh::default();
        assert!(!refresh.mark_dirty());
        assert_eq!(refresh.take_schedule(t0), None);

        let g1 = refresh.activate();
        assert!(refresh.mark_dirty());
        assert!(refresh.mark_dirty());
        let first = refresh.take_schedule(t0).expect("first refresh scheduled");
        assert_eq!(first.generation, g1);
        assert_eq!(first.delay, Duration::ZERO);
        // Further changes while already queued coalesce into the pending pass.
        assert!(refresh.mark_dirty());
        assert_eq!(refresh.take_schedule(t0), None);

        assert!(refresh.begin(first.generation, first.token, t0));
        assert!(!refresh.is_dirty());
        assert!(!refresh.is_queued());
        // A duplicate callback for the same pass is a no-op.
        assert!(!refresh.begin(first.generation, first.token, t0));
        refresh.note_drawn(g1, t0);

        // Later changes schedule another pass (throttled until the interval expires).
        assert!(refresh.mark_dirty());
        let next = refresh
            .take_schedule(t0 + Duration::from_millis(50))
            .expect("trailing refresh scheduled");
        assert_eq!(next.generation, g1);
        assert_ne!(next.token, first.token);
        assert_eq!(next.delay, REFRESH_MIN_INTERVAL - Duration::from_millis(50));
    }

    #[test]
    fn preview_refresh_throttles_first_now_last_not_lost_none_after_dismiss() {
        let t0 = Instant::now();
        let refresh = PreviewRefresh::default();
        let g1 = refresh.activate();

        // First change draws at once.
        assert!(refresh.mark_dirty());
        let first = refresh.take_schedule(t0).expect("first change immediate");
        assert_eq!(first.delay, Duration::ZERO);
        assert!(refresh.begin(first.generation, first.token, t0));
        refresh.note_drawn(g1, t0 + Duration::from_millis(15));

        // Repeated updates within the throttle window coalesce into one trailing draw.
        let t_second = t0 + Duration::from_millis(45);
        assert!(refresh.mark_dirty());
        let trailing = refresh
            .take_schedule(t_second)
            .expect("trailing redraw scheduled");
        assert_eq!(
            trailing.delay,
            REFRESH_MIN_INTERVAL - Duration::from_millis(30)
        );
        // More rapid updates before the timer fires keep the single pending pass.
        assert!(refresh.mark_dirty());
        assert_eq!(refresh.take_schedule(t0 + Duration::from_millis(120)), None);
        assert!(refresh.mark_dirty());
        assert_eq!(refresh.take_schedule(t0 + Duration::from_millis(240)), None);

        // When the interval is up, the trailing pass draws the latest state.
        let t_draw2 = t0 + Duration::from_millis(265);
        assert!(refresh.begin(trailing.generation, trailing.token, t_draw2));
        refresh.note_drawn(g1, t_draw2 + Duration::from_millis(15));
        assert_eq!(
            refresh.take_schedule(t_draw2 + Duration::from_millis(15)),
            None
        );

        // After a quiet gap longer than the interval, the next change draws at once again.
        let t_quiet = t_draw2 + Duration::from_millis(15) + REFRESH_MIN_INTERVAL;
        assert!(refresh.mark_dirty());
        let after_quiet = refresh
            .take_schedule(t_quiet)
            .expect("change after quiet gap immediate");
        assert_eq!(after_quiet.delay, Duration::ZERO);
        assert!(refresh.begin(after_quiet.generation, after_quiet.token, t_quiet));
        refresh.note_drawn(g1, t_quiet);

        // A delayed trailing pass cancelled by dismissal draws nothing, and no
        // further change schedules anything afterwards.
        assert!(refresh.mark_dirty());
        let pending = refresh
            .take_schedule(t_quiet + Duration::from_millis(20))
            .expect("pending trailing pass");
        assert!(pending.delay > Duration::ZERO);
        refresh.clear();
        assert!(!refresh.begin(
            pending.generation,
            pending.token,
            t_quiet + REFRESH_MIN_INTERVAL
        ));
        assert!(!refresh.mark_dirty());
        assert_eq!(refresh.take_schedule(t_quiet + REFRESH_MIN_INTERVAL), None);
    }

    #[test]
    fn preview_refresh_schedules_one_settle_redraw_after_uikit_animation_and_stops_on_dismiss() {
        assert_eq!(animation_settle_delay(0.0, 0.0), None);
        assert_eq!(animation_settle_delay(100.0, -5.0), None);
        assert_eq!(animation_settle_delay(f32::NAN, 600.0), None);
        assert_eq!(animation_settle_delay(0.0, f32::INFINITY), None);
        assert_eq!(
            animation_settle_delay(100.0, 600.0),
            Some(Duration::from_millis(700) + SETTLE_SLACK)
        );

        let t0 = Instant::now();
        let refresh = PreviewRefresh::default();
        let g1 = refresh.activate();

        // A batch starts a 600 ms UIKit layout animation (settle at +650 ms).
        let settle = t0 + Duration::from_millis(650);
        assert!(refresh.mark_dirty());
        assert!(refresh.note_settle_at(settle));
        // First pass draws immediately, catching the animation in flight.
        let first = refresh.take_schedule(t0).expect("first draw immediate");
        assert_eq!(first.delay, Duration::ZERO);
        let t_draw1_start = t0 + Duration::from_millis(10);
        let t_draw1_end = t0 + Duration::from_millis(25);
        assert!(refresh.begin(first.generation, first.token, t_draw1_start));
        refresh.note_drawn(g1, t_draw1_end);

        // Because the draw finished before `settle`, one follow-up draw is scheduled for `settle`.
        let settle_pass = refresh
            .take_schedule(t_draw1_end)
            .expect("settle redraw scheduled");
        assert_eq!(settle_pass.delay, Duration::from_millis(625));

        // A new content change arriving before `settle` preempts the long timer to draw
        // at the 250 ms throttle boundary instead of waiting the full 650 ms.
        let t_update = t0 + Duration::from_millis(100);
        assert!(refresh.mark_dirty());
        let urgent = refresh
            .take_schedule(t_update)
            .expect("new content change preempts distant settle timer");
        assert_ne!(urgent.token, settle_pass.token);
        assert_eq!(urgent.delay, Duration::from_millis(175));
        // The superseded settle timer becomes a no-op.
        assert!(!refresh.begin(settle_pass.generation, settle_pass.token, settle));

        // After the urgent draw completes, the settle redraw is scheduled again for `settle`.
        let t_draw2_end = t0 + Duration::from_millis(290);
        assert!(refresh.begin(
            urgent.generation,
            urgent.token,
            t0 + Duration::from_millis(275)
        ));
        refresh.note_drawn(g1, t_draw2_end);
        let settle_pass2 = refresh
            .take_schedule(t_draw2_end)
            .expect("settle redraw rescheduled after urgent draw");
        assert_eq!(settle_pass2.delay, Duration::from_millis(360));

        // Once `settle` arrives, the redraw clears `settle_at` and nothing further is queued.
        assert!(refresh.begin(settle_pass2.generation, settle_pass2.token, settle));
        refresh.note_drawn(g1, settle + Duration::from_millis(15));
        assert_eq!(
            refresh.take_schedule(settle + Duration::from_millis(15)),
            None
        );

        // A short animation (< 250 ms) still obeys the 250 ms throttle window.
        let t_short = settle + Duration::from_millis(40);
        assert!(refresh.note_settle_at(t_short + Duration::from_millis(80)));
        let throttled = refresh
            .take_schedule(t_short)
            .expect("short settle scheduled");
        assert_eq!(throttled.delay, Duration::from_millis(225));

        // Dismissal cancels a pending settle timer and blocks new ones.
        refresh.clear();
        assert!(!refresh.begin(
            throttled.generation,
            throttled.token,
            t_short + Duration::from_secs(1)
        ));
        assert!(!refresh.note_settle_at(t_short + Duration::from_secs(2)));
        assert_eq!(
            refresh.take_schedule(t_short + Duration::from_secs(2)),
            None
        );
    }

    #[test]
    fn preview_refresh_keeps_settle_when_urgent_draw_spans_deadline() {
        let t0 = Instant::now();
        let refresh = PreviewRefresh::default();
        let g1 = refresh.activate();

        // A 600 ms animation sets settle at +650 ms; initial draw completes at +20 ms.
        let settle = t0 + Duration::from_millis(650);
        assert!(refresh.mark_dirty());
        assert!(refresh.note_settle_at(settle));
        let first = refresh.take_schedule(t0).expect("first draw scheduled");
        assert!(refresh.begin(first.generation, first.token, t0 + Duration::from_millis(5)));
        refresh.note_drawn(g1, t0 + Duration::from_millis(20));
        let _settle_timer = refresh
            .take_schedule(t0 + Duration::from_millis(20))
            .expect("settle timer scheduled");

        // An urgent update starts drawing 5 ms BEFORE `settle`, capturing the mid-animation frame,
        // and its synchronous snapshot finishes 25 ms AFTER `settle`.
        let t_urgent_start = settle - Duration::from_millis(5);
        let t_urgent_end = settle + Duration::from_millis(25);
        assert!(refresh.mark_dirty());
        let urgent = refresh
            .take_schedule(t_urgent_start)
            .expect("urgent update preempts settle timer");
        assert_eq!(urgent.delay, Duration::ZERO);
        assert!(refresh.begin(urgent.generation, urgent.token, t_urgent_start));
        refresh.note_drawn(g1, t_urgent_end);

        // `note_drawn` must NOT have cleared `settle_at`: one final settled pass is rescheduled
        // after the 250 ms throttle window, and clears `settle_at` once it begins.
        let final_pass = refresh
            .take_schedule(t_urgent_end)
            .expect("final settle redraw must still be scheduled");
        assert_eq!(final_pass.delay, REFRESH_MIN_INTERVAL);
        let t_final_start = t_urgent_end + REFRESH_MIN_INTERVAL;
        assert!(refresh.begin(final_pass.generation, final_pass.token, t_final_start));
        refresh.note_drawn(g1, t_final_start + Duration::from_millis(15));
        assert_eq!(
            refresh.take_schedule(t_final_start + Duration::from_millis(15)),
            None
        );
    }

    #[test]
    fn preview_refresh_stops_on_dismissal_and_ignores_stale_turn() {
        let t0 = Instant::now();
        let refresh = PreviewRefresh::default();
        let g1 = refresh.activate();
        assert!(refresh.mark_dirty());
        let s1 = refresh.take_schedule(t0).expect("s1 scheduled");
        assert_eq!(s1.generation, g1);

        // Menu dismissal starts while the refresh is still queued.
        refresh.clear();
        assert!(!refresh.begin(s1.generation, s1.token, t0));
        // Content changes during dismissal never schedule a redraw.
        assert!(!refresh.mark_dirty());
        assert_eq!(refresh.take_schedule(t0), None);

        // Re-opening gets a fresh generation and resets throttle; stale callbacks cannot disturb it.
        let g2 = refresh.activate();
        assert_ne!(g1, g2);
        assert!(refresh.mark_dirty());
        let s2 = refresh.take_schedule(t0).expect("s2 scheduled");
        assert_eq!(s2.generation, g2);
        assert_eq!(s2.delay, Duration::ZERO);
        assert!(!refresh.begin(s1.generation, s1.token, t0));
        assert!(!refresh.begin(s2.generation, s1.token, t0));
        assert!(refresh.is_queued());
        assert!(refresh.begin(s2.generation, s2.token, t0));
    }

    #[test]
    fn preview_refresh_reschedules_change_arriving_mid_refresh_unless_dismissed() {
        let t0 = Instant::now();
        let refresh = PreviewRefresh::default();
        let g1 = refresh.activate();
        assert!(refresh.mark_dirty());
        let s1 = refresh.take_schedule(t0).expect("s1 scheduled");

        assert!(refresh.begin(s1.generation, s1.token, t0));
        assert!(refresh.mark_dirty());
        refresh.note_drawn(g1, t0);
        let s2 = refresh.take_schedule(t0).expect("s2 scheduled");
        assert_eq!(s2.generation, g1);
        assert_eq!(s2.delay, REFRESH_MIN_INTERVAL);

        // If dismissal happens mid-refresh, no follow-up pass is scheduled.
        assert!(refresh.begin(s2.generation, s2.token, t0 + REFRESH_MIN_INTERVAL));
        assert!(refresh.mark_dirty());
        refresh.clear();
        assert_eq!(refresh.take_schedule(t0 + REFRESH_MIN_INTERVAL), None);
    }
}
