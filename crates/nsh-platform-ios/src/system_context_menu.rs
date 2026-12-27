//! `nsh/base`'s `ContextMenu` given `items`, on iOS: the system's context
//! menu (`UIContextMenuInteraction`), made from the mounted items, which
//! change an open one too, and answered natively; the trigger is what the
//! system lifts, or the app's preview when it has one. JS hears about it
//! afterwards: `open`, then a chosen action's `select` with the app's id
//! (or `previewPress`), then `close`; an action that keeps the menu open is a `selectOpen`, told at
//! once.
//! Also hosts [`NshLinkMenu`], a single root/modal `UIContextMenuInteraction`
//! for `TextView` link context menus so each `TextView` mounts no component of
//! its own.

use std::{
    cell::{Cell, RefCell},
    ptr::NonNull,
    rc::Rc,
    sync::Arc,
};

use block2::RcBlock;
use dispatch2::{DispatchQueue, MainThreadBound};
use nsh_core::{
    AttributedText, EventKind, EventPayload, JsonValue, LinkMenu, PayloadValue, ROOT_ID,
};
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
    UIContextMenuInteractionDelegate, UIInteraction, UIMenu, UIMenuElement, UIPreviewParameters,
    UIResponder, UITargetedPreview, UIView, UIViewController, UIWindow,
};

use crate::{
    component::{ComponentContext, ComponentFactory, NativeComponent},
    decor::PreviewBorder,
    native_view::NshView,
    system_menu_button::{
        Choose, Chosen, Entry, keep_item_order, parse_items, update_open, whole_menu,
    },
    text_view::TextView,
};

/// One opening of a `ContextMenu` (or a link menu presented through an
/// enclosing `ContextMenu`'s interaction). UIKit runs a chosen action's
/// handler around the dismissal, in no order it promises, so the choice waits
/// here for the dismissal and both are told together, the choice first.
struct Opening {
    /// Whether this opening is a `TextView` link menu rather than the
    /// `ContextMenu`'s own menu (suppresses the `ContextMenu`'s `open`/`close`).
    is_link: bool,
    /// The chosen action's id (or the preview pressed), not told yet.
    chosen: RefCell<Option<Choice>>,
    /// The dismissal was told: a choice now is told at once.
    ended: Cell<bool>,
}

impl Opening {
    fn new(is_link: bool) -> Self {
        Self {
            is_link,
            chosen: RefCell::new(None),
            ended: Cell::new(false),
        }
    }

    fn choose(&self, choice: Choice, context: &ComponentContext) {
        if self.ended.get() {
            choice.tell(context);
        } else {
            self.chosen.replace(Some(choice));
        }
    }
}

/// One opening of the root/modal [`NshLinkMenu`].
#[derive(Default)]
struct LinkOpening {
    chosen: RefCell<Option<(String, u32, String)>>,
    ended: Cell<bool>,
}

impl LinkOpening {
    fn choose(&self, id: String, owner: u32, url: String, control: &EngineControl) {
        if self.ended.get() {
            dispatch_link_select(control, owner, &id, &url);
        } else {
            self.chosen.replace(Some((id, owner, url)));
        }
    }
}

/// What the user chose in the menu.
enum Choice {
    /// An action of the `ContextMenu` itself.
    Action(Chosen),
    /// A `TextView` link menu action routed back to its owning `TextView`.
    LinkAction {
        chosen: Chosen,
        owner: u32,
        url: String,
    },
    /// The app's preview.
    Preview,
}

impl Choice {
    fn tell(self, context: &ComponentContext) {
        match self {
            Choice::Action(chosen) => chosen.tell(context),
            Choice::LinkAction { chosen, owner, url } => {
                dispatch_link_select(context.control(), owner, &chosen.id, &url);
            }
            Choice::Preview => context.emit("previewPress", JsonValue::Null),
        }
    }
}

fn dispatch_link_select(control: &EngineControl, owner: u32, id: &str, url: &str) {
    control.dispatch_event(
        ROOT_ID,
        EventKind::Menu,
        EventPayload::Map(vec![
            ("id", PayloadValue::Number(f64::from(owner))),
            ("item", PayloadValue::Str(id.to_owned())),
            ("url", PayloadValue::Str(url.to_owned())),
        ]),
    );
}

/// Preview target for a lifted `TextView` link.
enum LinkPreviewTarget {
    TextRange {
        view: Weak<TextView>,
        text: Arc<AttributedText>,
        start: usize,
        end: usize,
    },
    View(Weak<UIView>),
}

/// Resolved `TextView` link hit at the interaction location.
struct LinkHit {
    url: String,
    owner: u32,
    entries: Vec<Entry>,
    target: LinkPreviewTarget,
}

/// Active link preview retained through dismissal.
struct OpenLink {
    target: LinkPreviewTarget,
}

struct Ivars {
    entries: RefCell<Vec<Entry>>,
    title: RefCell<String>,
    disabled: Cell<bool>,
    /// The app gave a `preview` (beside the component in its wrapper).
    previews: Cell<bool>,
    /// Active `TextView` link preview while this interaction is presenting a
    /// descendant link menu (`None` when showing the `ContextMenu`'s own menu).
    open_link: RefCell<Option<OpenLink>>,
    shown: Cell<bool>,
    /// Items or title changed before `willDisplay`: apply once the menu is
    /// there.
    stale: Cell<bool>,
    /// Dismissals whose animation has not finished yet (see [`Ending`]).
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
            animator.setPreferredCommitStyle(UIContextMenuInteractionCommitStyle::Dismiss);
            if let Some(opening) = self.ivars().opening.borrow().clone()
                && !opening.is_link
            {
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
            ivars.shown.set(true);
            if ivars.opening.borrow().as_ref().is_some_and(|o| o.is_link) {
                return;
            }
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
            let ivars = self.ivars();
            ivars.shown.set(false);
            let ending = ivars.ending.clone();
            ending.begin();
            // Told once the menu went, a turn later, by when a chosen
            // action's handler has run: its `select` goes first, in the same
            // turn, so JS always hears the choice before the dismissal. A
            // handler running later still is told at once, after it.
            let (context, opening, mtm) = (ivars.context.clone(), ivars.opening.take(), self.mtm());
            let preview_border = Rc::new(RefCell::new(ivars.preview_border.take()));
            let menu_weak = Weak::from_retained(&self.retain());
            let close = move || {
                let context = context.clone();
                let opening = MainThreadBound::new(opening.clone(), mtm);
                let preview_border = MainThreadBound::new(preview_border.clone(), mtm);
                let ending = MainThreadBound::new(ending.clone(), mtm);
                let open_link = MainThreadBound::new(menu_weak.clone(), mtm);
                DispatchQueue::main().exec_async(move || {
                    let mtm = MainThreadMarker::new().expect("main queue");
                    let ending = ending.into_inner(mtm);
                    let opening = opening.into_inner(mtm);
                    let preview_border = preview_border.into_inner(mtm);
                    if let Some(border) = preview_border.borrow_mut().take() {
                        border.restore();
                    }
                    let is_link = opening.as_ref().is_some_and(|o| o.is_link);
                    if let Some(opening) = opening {
                        opening.ended.set(true);
                        if let Some(choice) = opening.chosen.take() {
                            choice.tell(&context);
                        }
                    }
                    if let Some(menu) = open_link.into_inner(mtm).load()
                        && !menu.ivars().shown.get()
                        && menu.ivars().opening.borrow().is_none()
                    {
                        menu.ivars().open_link.replace(None);
                    }
                    if !is_link {
                        context.emit("close", JsonValue::Null);
                    }
                    ending.finish();
                });
            };
            match animator {
                Some(animator) => animator.addCompletion(&RcBlock::new(close)),
                None => close(),
            }
        }
    }
);

pub(crate) struct LinkMenuIvars {
    control: EngineControl,
    active_menus: Rc<Cell<usize>>,
    open_link: RefCell<Option<OpenLink>>,
    opening: RefCell<Option<Rc<LinkOpening>>>,
    preview_border: RefCell<Option<PreviewBorder>>,
    shown: Cell<bool>,
    ending: Rc<Ending>,
    interaction: RefCell<Option<(Retained<UIContextMenuInteraction>, Weak<UIView>)>>,
}

define_class!(
    /// Root/modal `UIContextMenuInteraction` delegate serving `TextView` link
    /// context menus without mounting a component per `TextView`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = LinkMenuIvars]
    pub(crate) struct NshLinkMenu;

    unsafe impl NSObjectProtocol for NshLinkMenu {}

    unsafe impl UIContextMenuInteractionDelegate for NshLinkMenu {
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
            self.ivars().shown.set(true);
        }

        #[unsafe(method(contextMenuInteraction:willEndForConfiguration:animator:))]
        fn will_end(
            &self,
            _interaction: &UIContextMenuInteraction,
            _configuration: &UIContextMenuConfiguration,
            animator: Option<&ProtocolObject<dyn UIContextMenuInteractionAnimating>>,
        ) {
            let ivars = self.ivars();
            ivars.shown.set(false);
            let ending = ivars.ending.clone();
            ending.begin();
            let (control, opening, mtm) = (ivars.control.clone(), ivars.opening.take(), self.mtm());
            let preview_border = Rc::new(RefCell::new(ivars.preview_border.take()));
            let menu_weak = Weak::from_retained(&self.retain());
            let close = move || {
                let control = control.clone();
                let opening = MainThreadBound::new(opening.clone(), mtm);
                let preview_border = MainThreadBound::new(preview_border.clone(), mtm);
                let ending = MainThreadBound::new(ending.clone(), mtm);
                let open_link = MainThreadBound::new(menu_weak.clone(), mtm);
                DispatchQueue::main().exec_async(move || {
                    let mtm = MainThreadMarker::new().expect("main queue");
                    let ending = ending.into_inner(mtm);
                    let opening = opening.into_inner(mtm);
                    let preview_border = preview_border.into_inner(mtm);
                    if let Some(border) = preview_border.borrow_mut().take() {
                        border.restore();
                    }
                    if let Some(opening) = opening {
                        opening.ended.set(true);
                        if let Some((id, owner, url)) = opening.chosen.take() {
                            dispatch_link_select(&control, owner, &id, &url);
                        }
                    }
                    if let Some(menu) = open_link.into_inner(mtm).load()
                        && !menu.ivars().shown.get()
                        && menu.ivars().opening.borrow().is_none()
                    {
                        menu.ivars().open_link.replace(None);
                    }
                    ending.finish();
                });
            };
            match animator {
                Some(animator) => animator.addCompletion(&RcBlock::new(close)),
                None => close(),
            }
        }
    }
);

impl NshLinkMenu {
    /// Attaches a `UIContextMenuInteraction` to `view` (the surface root or a
    /// modal root) for `TextView` link context menus.
    pub(crate) fn attach(
        view: &UIView,
        mtm: MainThreadMarker,
        control: EngineControl,
        active_menus: Rc<Cell<usize>>,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(LinkMenuIvars {
            control,
            active_menus,
            open_link: RefCell::default(),
            opening: RefCell::default(),
            preview_border: RefCell::default(),
            shown: Cell::new(false),
            ending: Rc::default(),
            interaction: RefCell::default(),
        });
        // SAFETY: NSObject's designated initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        let interaction = UIContextMenuInteraction::initWithDelegate(
            UIContextMenuInteraction::alloc(mtm),
            ProtocolObject::from_ref(&*this),
        );
        // SAFETY: UIView's `addInteraction:` with a UIInteraction; the view
        // keeps it, the interaction keeps its delegate weakly.
        let () = unsafe { msg_send![view, addInteraction: &*interaction] };
        this.ivars()
            .interaction
            .replace(Some((interaction, Weak::from_retained(&view.retain()))));
        this
    }

    pub(crate) fn detach(&self) {
        if let Some(border) = self.ivars().preview_border.take() {
            border.restore();
        }
        self.ivars().open_link.replace(None);
        if let Some((interaction, view)) = self.ivars().interaction.take()
            && let Some(view) = view.load()
        {
            // SAFETY: UIView's `removeInteraction:` with one it holds.
            let () = unsafe { msg_send![&*view, removeInteraction: &*interaction] };
        }
    }

    fn configuration(
        &self,
        interaction: &UIContextMenuInteraction,
        location: CGPoint,
    ) -> Option<Retained<UIContextMenuConfiguration>> {
        let ivars = self.ivars();
        if ivars.active_menus.get() == 0 || ivars.ending.under_way() {
            return None;
        }
        let host = interaction.view()?;
        let LinkTarget::Owned(hit) = link_target_at(&host, location, true) else {
            return None;
        };
        if let Some(border) = ivars.preview_border.take() {
            border.restore();
        }
        ivars
            .open_link
            .replace(Some(OpenLink { target: hit.target }));
        let mtm = self.mtm();
        let opening = Rc::new(LinkOpening::default());
        ivars.opening.replace(Some(opening.clone()));
        let choose: Choose = {
            let (opening, control) = (opening.clone(), ivars.control.clone());
            let (owner, url) = (hit.owner, hit.url.clone());
            Rc::new(move |chosen: Chosen| {
                opening.choose(chosen.id, owner, url.clone(), &control);
            })
        };
        Some(make_link_configuration(
            &hit.url,
            &hit.entries,
            &choose,
            mtm,
        ))
    }

    fn preview(&self) -> Option<Retained<UITargetedPreview>> {
        let open = self.ivars().open_link.borrow();
        let open = open.as_ref()?;
        link_preview(open, &self.ivars().preview_border, self.mtm())
    }
}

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

impl NshContextMenu {
    fn new(mtm: MainThreadMarker, context: ComponentContext) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars {
            entries: RefCell::default(),
            title: RefCell::default(),
            disabled: Cell::new(false),
            previews: Cell::new(false),
            open_link: RefCell::default(),
            shown: Cell::new(false),
            stale: Cell::new(false),
            ending: Rc::default(),
            context,
            interaction: RefCell::default(),
            trigger: RefCell::default(),
            preview_border: RefCell::default(),
            opening: RefCell::default(),
        });
        // SAFETY: UIView's designated initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.setUserInteractionEnabled(false);
        this
    }

    /// The view the interaction goes on (the view around `ContextMenu`'s
    /// wrapper) and the wrapper itself (which holds the component and its
    /// preview).
    fn host(&self) -> Option<(Retained<UIView>, Retained<UIView>)> {
        let container = self.superview()?;
        let wrapper = container.superview()?;
        let host = wrapper.superview()?;
        Some((host, wrapper))
    }

    /// The app's preview, laid out out of sight beside the component's
    /// container: the holder's content.
    fn preview_view(&self) -> Option<Retained<UIView>> {
        let container = self.superview()?;
        let wrapper = container.superview()?;
        let holder = wrapper
            .subviews()
            .iter()
            .find(|view| !std::ptr::eq::<UIView>(&**view, &*container))?;
        let preview = holder.subviews().firstObject()?;
        let size = preview.bounds().size;
        (preview.window().is_some() && size.width >= 1.0 && size.height >= 1.0).then_some(preview)
    }

    /// Puts the interaction on the view around the trigger, moving it there
    /// from where it was.
    fn attach(&self) {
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
        self.restore_preview_border();
        self.ivars().open_link.replace(None);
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

    fn present_link(&self, hit: LinkHit) -> Retained<UIContextMenuConfiguration> {
        let ivars = self.ivars();
        self.restore_preview_border();
        ivars.trigger.replace(None);
        ivars
            .open_link
            .replace(Some(OpenLink { target: hit.target }));
        let mtm = self.mtm();
        let opening = Rc::new(Opening::new(true));
        ivars.opening.replace(Some(opening.clone()));
        ivars.stale.set(false);
        let choose: Choose = {
            let (opening, context) = (opening.clone(), ivars.context.clone());
            let (owner, url) = (hit.owner, hit.url.clone());
            Rc::new(move |chosen: Chosen| {
                opening.choose(
                    Choice::LinkAction {
                        chosen,
                        owner,
                        url: url.clone(),
                    },
                    &context,
                );
            })
        };
        make_link_configuration(&hit.url, &hit.entries, &choose, mtm)
    }

    /// The menu about the trigger at `location` (in the interaction's view),
    /// none when the menu is disabled or empty, the last one is still going
    /// away, or nothing is there. An eligible `TextView` link inside this
    /// trigger is presented directly here so UIKit sees one interaction
    /// respond regardless of ancestor `NshLinkMenu` fallthrough.
    fn configuration(
        &self,
        interaction: &UIContextMenuInteraction,
        location: CGPoint,
    ) -> Option<Retained<UIContextMenuConfiguration>> {
        let ivars = self.ivars();
        if ivars.ending.under_way() {
            return None;
        }
        let host = interaction.view()?;
        match link_target_at(&host, location, false) {
            LinkTarget::Owned(hit) => return Some(self.present_link(hit)),
            LinkTarget::HandledByInner => return None,
            LinkTarget::Miss => {}
        }
        if ivars.disabled.get() || ivars.entries.borrow().is_empty() {
            return None;
        }
        let (_, wrapper) = self.host()?;
        let trigger = drawn(trigger_at(&host, &wrapper, location)?);
        self.restore_preview_border();
        ivars.open_link.replace(None);
        ivars.trigger.replace(Some(Weak::from_retained(&trigger)));
        let mtm = self.mtm();
        let opening = Rc::new(Opening::new(false));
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
                let picture = this
                    .load()
                    .and_then(|menu| menu.preview_view())
                    .and_then(|view| picture(&view, mtm));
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
        if ivars.open_link.borrow().is_some() {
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
            interaction.dismissMenu();
        } else {
            update_open(&interaction, &self.menu(&opening));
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
        if let Some(open) = self.ivars().open_link.borrow().as_ref() {
            return link_preview(open, &self.ivars().preview_border, self.mtm());
        }
        let trigger = self.ivars().trigger.borrow().as_ref()?.load()?;
        preview_view_target(&trigger, &self.ivars().preview_border, self.mtm())
    }
}

fn make_link_configuration(
    url: &str,
    entries: &[Entry],
    choose: &Choose,
    mtm: MainThreadMarker,
) -> Retained<UIContextMenuConfiguration> {
    let title = nsh_base::text_view::link_menu_origin(url).unwrap_or_default();
    let menu = whole_menu(&title, entries, choose, mtm);
    let provider =
        RcBlock::new(move |_: NonNull<NSArray<UIMenuElement>>| Retained::as_ptr(&menu).cast_mut());
    // SAFETY: no previewProvider (the link's own line rects or image are lifted
    // via highlight_preview; never loads the destination URL) and an
    // actionProvider block whose menu stays alive for the block's lifetime.
    let configuration = unsafe {
        UIContextMenuConfiguration::configurationWithIdentifier_previewProvider_actionProvider(
            None,
            std::ptr::null_mut(),
            RcBlock::as_ptr(&provider),
            mtm,
        )
    };
    keep_item_order(&configuration);
    configuration
}

fn link_preview(
    open: &OpenLink,
    preview_border: &RefCell<Option<PreviewBorder>>,
    mtm: MainThreadMarker,
) -> Option<Retained<UITargetedPreview>> {
    match &open.target {
        LinkPreviewTarget::TextRange {
            view,
            text,
            start,
            end,
        } => {
            let tv = view.load()?;
            tv.window()?;
            let current = tv.attributed()?;
            if !Arc::ptr_eq(&current, text) {
                return None;
            }
            let rects: Vec<CGRect> = tv
                .range_rects(*start, *end)
                .into_iter()
                .map(|(r, ..)| r)
                .collect();
            let path = link_rects_path(&rects)?;
            let parameters = UIPreviewParameters::new(mtm);
            parameters.setVisiblePath(Some(&path));
            Some(UITargetedPreview::initWithView_parameters(
                UITargetedPreview::alloc(mtm),
                &tv,
                &parameters,
            ))
        }
        LinkPreviewTarget::View(view) => {
            let target = view.load()?;
            preview_view_target(&target, preview_border, mtm)
        }
    }
}

fn preview_view_target(
    trigger: &UIView,
    preview_border: &RefCell<Option<PreviewBorder>>,
    mtm: MainThreadMarker,
) -> Option<Retained<UITargetedPreview>> {
    trigger.window()?;
    if !preview_border
        .borrow()
        .as_ref()
        .is_some_and(|b| b.matches(trigger))
    {
        if let Some(border) = preview_border.take() {
            border.restore();
        }
        preview_border.replace(PreviewBorder::take(trigger));
    }
    let parameters = UIPreviewParameters::new(mtm);
    parameters.setVisiblePath(Some(&crate::decor::outline(trigger)));
    Some(UITargetedPreview::initWithView_parameters(
        UITargetedPreview::alloc(mtm),
        trigger,
        &parameters,
    ))
}

/// A controller showing a picture of `view` at its size: what the system
/// lifts beside the menu.
fn picture(view: &UIView, mtm: MainThreadMarker) -> Option<Retained<UIViewController>> {
    let bounds = view.bounds();
    view.layoutIfNeeded();
    // SAFETY: UIGraphicsImageRenderer draws on this (main) thread; the
    // block runs inside `imageWithActions:`. UIImageView takes the image.
    let shown: Retained<UIView> = unsafe {
        let renderer_class = objc2::runtime::AnyClass::get(c"UIGraphicsImageRenderer")?;
        let renderer: Retained<objc2::runtime::AnyObject> =
            msg_send![msg_send![renderer_class, alloc], initWithBounds: bounds];
        let source = view.retain();
        let draw = RcBlock::new(move |_context: *mut objc2::runtime::AnyObject| {
            let _: bool =
                msg_send![&*source, drawViewHierarchyInRect: bounds, afterScreenUpdates: true];
        });
        let image: Option<Retained<objc2::runtime::AnyObject>> =
            msg_send![&*renderer, imageWithActions: &*draw];
        let image = image?;
        let image_view_class = objc2::runtime::AnyClass::get(c"UIImageView")?;
        msg_send![msg_send![image_view_class, alloc], initWithImage: &*image]
    };
    let controller = UIViewController::new(mtm);
    shown.setFrame(bounds);
    controller.setView(Some(&shown));
    controller.setPreferredContentSize(bounds.size);
    Some(controller)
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
                ivars
                    .previews
                    .set(value.and_then(JsonValue::as_bool).unwrap_or(false));
            }
            "disabled" => {
                ivars
                    .disabled
                    .set(value.and_then(JsonValue::as_bool).unwrap_or(false));
            }
            // The app closing it; the system has no way to open one.
            "open" => {
                if value.and_then(JsonValue::as_bool) == Some(false)
                    && ivars.shown.get()
                    && ivars.open_link.borrow().is_none()
                    && let Some((interaction, _)) = &*ivars.interaction.borrow()
                {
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

/// Whether `at` (in `area`'s coordinates) sits on a `TextView` link with an
/// eligible touch menu (so `SelectableView` touch long-press yields).
pub(crate) fn over_link_menu(area: &UIView, at: CGPoint) -> bool {
    find_link_at(area, at, None).is_some()
}

/// Finds an `NshContextMenu` attached to `view` matching `pred`.
fn context_menu_on(
    view: &UIView,
    pred: impl Fn(&NshContextMenu) -> bool,
) -> Option<Retained<NshContextMenu>> {
    for interaction in view.interactions().iter() {
        let Ok(cm) = interaction.downcast::<UIContextMenuInteraction>() else {
            continue;
        };
        let Some(delegate) = cm.delegate() else {
            continue;
        };
        let obj: &objc2::runtime::AnyObject = ProtocolObject::as_ref(&*delegate);
        if let Some(menu) = obj.downcast_ref::<NshContextMenu>()
            && pred(menu)
        {
            return Some(menu.retain());
        }
    }
    None
}

fn has_any_context_menu_on(view: &UIView) -> bool {
    context_menu_on(view, |_| true).is_some()
}

/// Whether `view` owns an active `NshContextMenu` (non-disabled, non-empty).
fn has_active_context_menu_on(view: &UIView) -> bool {
    context_menu_on(view, |menu| {
        let ivars = menu.ivars();
        !ivars.disabled.get() && !ivars.entries.borrow().is_empty()
    })
    .is_some()
}

/// Walks up from `scope.hitTest_withEvent(location, None)` to locate the
/// innermost `TextView` link carrying `LinkMenu` metadata, stopping if an
/// active inner `ContextMenu` sits closer to the hit than the link.
fn find_link_at(
    scope: &UIView,
    location: CGPoint,
    stop_at: Option<&UIView>,
) -> Option<(LinkHit, Retained<UIView>)> {
    let hit = scope.hitTest_withEvent(location, None)?;
    let mut current = Some(hit);
    while let Some(view) = current {
        if let Some(tv) = view.downcast_ref::<TextView>() {
            let pt = scope.convertPoint_toView(location, Some(tv));
            if let Some((link, href, menu, text)) = tv.link_with_menu_at(pt) {
                let entries = link_entries(&menu, &href);
                if entries.is_empty() {
                    return None;
                }
                return Some((
                    LinkHit {
                        url: href.to_string(),
                        owner: menu.owner,
                        entries,
                        target: LinkPreviewTarget::TextRange {
                            view: Weak::from_retained(&tv.retain()),
                            text,
                            start: link.start as usize,
                            end: link.end as usize,
                        },
                    },
                    view,
                ));
            }
        } else if let Some(nv) = view.downcast_ref::<NshView>()
            && let Some((href, menu)) = nv.link_menu()
        {
            let entries = link_entries(&menu, &href);
            if entries.is_empty() {
                return None;
            }
            let target = drawn(view.clone());
            return Some((
                LinkHit {
                    url: href.to_string(),
                    owner: menu.owner,
                    entries,
                    target: LinkPreviewTarget::View(Weak::from_retained(&target)),
                },
                view,
            ));
        }
        let at_stop = stop_at.is_some_and(|stop| std::ptr::eq::<UIView>(&*view, stop));
        if !at_stop && has_active_context_menu_on(&view) {
            return None;
        }
        if at_stop {
            break;
        }
        current = view.superview();
    }
    None
}

/// Finds the `TextView` link under `location` in `scope` if `scope` is the
/// single interaction responsible for presenting it:
/// - An `NshContextMenu` (`include_scope == false`) claims the link only when
///   no closer `NshContextMenu` sits strictly below `scope`.
/// - Root/modal `NshLinkMenu` (`include_scope == true`) claims the link only
///   when no `NshContextMenu` sits anywhere on the chain up to and including
///   `scope`.
enum LinkTarget {
    Owned(LinkHit),
    HandledByInner,
    Miss,
}

fn link_target_at(scope: &UIView, location: CGPoint, include_scope: bool) -> LinkTarget {
    let Some((hit, link_view)) = find_link_at(scope, location, Some(scope)) else {
        return LinkTarget::Miss;
    };
    let mut current = Some(link_view);
    while let Some(view) = current {
        let at_scope = std::ptr::eq::<UIView>(&*view, scope);
        if (include_scope || !at_scope) && has_any_context_menu_on(&view) {
            return LinkTarget::HandledByInner;
        }
        if at_scope {
            return LinkTarget::Owned(hit);
        }
        current = view.superview();
    }
    LinkTarget::Miss
}

/// What `menu` shows for a link to `url`.
fn link_entries(menu: &LinkMenu, url: &str) -> Vec<Entry> {
    match &menu.items {
        None => vec![
            Entry::action("openLink".to_owned(), "Open Link".to_owned()),
            Entry::action("copyLink".to_owned(), "Copy Link".to_owned()),
        ],
        Some(items) => items
            .iter()
            .filter(|item| nsh_base::text_view::link_menu_shows(item, url))
            .map(|item| Entry::action(item.id.to_string(), item.label.to_string()))
            .collect(),
    }
}

fn link_rects_path(rects: &[CGRect]) -> Option<Retained<UIBezierPath>> {
    let mut any = false;
    let path = UIBezierPath::bezierPath();
    for rect in rects {
        if rect.size.width <= 0.0 || rect.size.height <= 0.0 {
            continue;
        }
        let padded = CGRect::new(
            CGPoint::new(rect.origin.x - 0.5, rect.origin.y - 1.0),
            CGSize::new(rect.size.width + 1.0, rect.size.height + 2.0),
        );
        let radius = 4.0_f64
            .min(padded.size.width / 2.0)
            .min(padded.size.height / 2.0);
        path.appendPath(&UIBezierPath::bezierPathWithRoundedRect_cornerRadius(
            padded, radius,
        ));
        any = true;
    }
    any.then_some(path)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use nsh_core::{LinkMenu, LinkMenuItem};
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};

    use super::{Ending, contains, link_entries};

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
    fn link_entries_builds_default_and_custom_items() {
        use crate::system_menu_button::Entry;
        let default_menu = LinkMenu {
            owner: 42,
            items: None,
            without: Vec::new(),
        };
        assert_eq!(
            link_entries(&default_menu, "https://example.com"),
            vec![
                Entry::action("openLink".to_owned(), "Open Link".to_owned()),
                Entry::action("copyLink".to_owned(), "Copy Link".to_owned()),
            ]
        );

        let custom_menu = LinkMenu {
            owner: 42,
            items: Some(Arc::from([
                LinkMenuItem {
                    id: Arc::from("bookmark"),
                    label: Arc::from("Bookmark"),
                    schemes: None,
                },
                LinkMenuItem {
                    id: Arc::from("write"),
                    label: Arc::from("Write"),
                    schemes: Some(Arc::from([Arc::from("mailto")])),
                },
            ])),
            without: Vec::new(),
        };
        assert_eq!(
            link_entries(&custom_menu, "https://example.com"),
            vec![Entry::action("bookmark".to_owned(), "Bookmark".to_owned())]
        );
        assert_eq!(
            link_entries(&custom_menu, "mailto:ada@example.com"),
            vec![
                Entry::action("bookmark".to_owned(), "Bookmark".to_owned()),
                Entry::action("write".to_owned(), "Write".to_owned()),
            ]
        );
    }
}
