//! `nsh/base`'s `ContextMenu` given `items`, on iOS: the system's context
//! menu (`UIContextMenuInteraction`), made from the mounted items, which
//! change an open one too, and answered natively; the trigger is what the
//! system lifts, or the app's preview when it has one. JS hears about it
//! afterwards: `open`, then a chosen action's `select` with the app's id
//! (or `previewPress`), then `close`; an action that keeps the menu open is a `selectOpen`, told at
//! once.
//!
//! With `links`, it is a `TextView`'s: the menu of the links in the view
//! around the component. A held link lifts by its own lines (a linked image
//! whole), the menu's title is where it goes, and a choice comes back as
//! `{ id, url }`.

use std::{
    cell::{Cell, RefCell},
    ptr::NonNull,
    rc::Rc,
    sync::Arc,
};

use block2::RcBlock;
use dispatch2::{DispatchQueue, MainThreadBound};
use nsh_core::{AttributedText, JsonValue};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
    rc::{Retained, Weak},
    runtime::ProtocolObject,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSCopying, NSObject, NSObjectProtocol};
use objc2_ui_kit::{
    UIBezierPath,    UIContextMenuConfiguration, UIContextMenuInteraction, UIContextMenuInteractionAnimating,
    UIContextMenuInteractionAppearance, UIContextMenuInteractionCommitAnimating,
    UIContextMenuInteractionCommitStyle, UIContextMenuInteractionDelegate, UIInteraction, UIMenu,
    UIMenuElement, UIPreviewParameters, UIResponder, UITargetedPreview, UIView, UIViewController,
    UIWindow,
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
    /// An action of a link's menu (`links`), and where the link went when
    /// the menu opened.
    Link(Chosen, Arc<str>),
    /// The app's preview.
    Preview,
}

impl Choice {
    fn tell(self, context: &ComponentContext) {
        match self {
            Choice::Action(chosen) => chosen.tell(context),
            Choice::Link(chosen, url) => {
                let event = if chosen.stays_open {
                    "selectOpen"
                } else {
                    "select"
                };
                context.emit(event, serde_json::json!({ "id": chosen.id, "url": &*url }));
            }
            Choice::Preview => context.emit("previewPress", JsonValue::Null),
        }
    }
}

/// The link a menu is about (`links`).
struct Link {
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

pub(crate) struct Ivars {
    entries: RefCell<Vec<Entry>>,
    title: RefCell<String>,
    disabled: Cell<bool>,
    /// The menu of the links in the view around the component.
    links: Cell<bool>,
    /// The link the current menu is about.
    link: RefCell<Option<Link>>,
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
            let close = move || {
                let context = context.clone();
                let opening = MainThreadBound::new(opening.clone(), mtm);
                let preview_border = MainThreadBound::new(preview_border.clone(), mtm);
                let ending = MainThreadBound::new(ending.clone(), mtm);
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
                        if let Some(choice) = opening.chosen.take() {
                            choice.tell(&context);
                        }
                    }
                    context.emit("close", JsonValue::Null);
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
            link: RefCell::default(),
            previews: Cell::new(false),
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

    /// The view the interaction goes on: the one around the component's
    /// container and its preview (`ContextMenu`'s wrapper), which holds the
    /// trigger; and the wrapper. A links' menu goes on the view the component
    /// is in, which has no wrapper of its own.
    fn host(&self) -> Option<(Retained<UIView>, Retained<UIView>)> {
        let container = self.superview()?;
        let wrapper = container.superview()?;
        if self.ivars().links.get() {
            return Some((wrapper.clone(), wrapper));
        }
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
        if ivars.disabled.get() || ivars.ending.under_way() || ivars.entries.borrow().is_empty() {
            return None;
        }
        let host = interaction.view()?;
        let link = link_at(&host, location);
        if ivars.links.get() {
            let (link, menu) = link?;
            if !std::ptr::eq::<Self>(&*menu, self) {
                return None;
            }
            self.restore_preview_border();
            ivars.link.replace(Some(link));
        } else {
            // A link in the trigger with a menu of its own shows that one.
            if link.is_some() {
                return None;
            }
            let (_, wrapper) = self.host()?;
            let trigger = drawn(trigger_at(&host, &wrapper, location)?);
            self.restore_preview_border();
            ivars.trigger.replace(Some(Weak::from_retained(&trigger)));
        }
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
        let url = ivars.link.borrow().as_ref().map(|link| link.url.clone());
        let origin = url.as_deref().and_then(origin);
        let choose: Choose = {
            let (opening, context) = (opening.clone(), ivars.context.clone());
            let this = Weak::from_retained(&self.retain());
            Rc::new(move |chosen: Chosen| {
                let (stays_open, single) = (chosen.stays_open, chosen.single);
                let choice = match &url {
                    Some(url) => Choice::Link(chosen, url.clone()),
                    None => Choice::Action(chosen),
                };
                if !stays_open {
                    return opening.choose(choice, &context);
                }
                choice.tell(&context);
                // UIKit moves a single-selection menu's check itself: made
                // again, on the main queue's next turn, the menu shows the
                // app's.
                if single && let Some(this) = this.load() {
                    this.update_soon();
                }
            })
        };
        let title = origin.unwrap_or_else(|| ivars.title.borrow().clone());
        whole_menu(&title, &ivars.entries.borrow(), &choose, mtm)
    }

    /// New items or a new title: an open menu shows them; without items it
    /// closes.
    fn update_shown(&self) {
        let ivars = self.ivars();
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
        let trigger = match &*self.ivars().link.borrow() {
            Some(Link {
                lifted: Lifted::Lines { view, text, range },
                ..
            }) => return lines_preview(&*view.load()?, text, range.clone(), self.mtm()),
            Some(Link {
                lifted: Lifted::View(view),
                ..
            }) => view.load()?,
            None => self.ivars().trigger.borrow().as_ref()?.load()?,
        };
        trigger.window()?;
        if !self
            .ivars()
            .preview_border
            .borrow()
            .as_ref()
            .is_some_and(|b| b.matches(&trigger))
        {
            self.restore_preview_border();
            self.ivars()
                .preview_border
                .replace(PreviewBorder::take(&trigger));
        }
        let mtm = self.mtm();
        let parameters = UIPreviewParameters::new(mtm);
        parameters.setVisiblePath(Some(&crate::decor::outline(&trigger)));
        Some(UITargetedPreview::initWithView_parameters(
            UITargetedPreview::alloc(mtm),
            &trigger,
            &parameters,
        ))
    }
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

/// The link at `at` (in `scope`'s coordinates) that has a menu (`links`),
/// and that menu: none where a `ContextMenu` closer to the finger has items.
fn link_at(scope: &UIView, at: CGPoint) -> Option<(Link, Retained<NshContextMenu>)> {
    let mut link = None;
    let mut next = scope.hitTest_withEvent(at, None);
    while let Some(view) = next {
        if link.is_none() {
            if let Some(text) = view.downcast_ref::<TextView>() {
                let at = scope.convertPoint_toView(at, Some(text));
                link = text.href_at(at).map(|(span, url, of)| Link {
                    url,
                    lifted: Lifted::Lines {
                        view: Weak::from_retained(&text.retain()),
                        text: Arc::downgrade(&of),
                        range: span.start as usize..span.end as usize,
                    },
                });
            } else if let Some(url) = view.downcast_ref::<NshView>().and_then(NshView::href) {
                link = Some(Link {
                    url,
                    lifted: Lifted::View(Weak::from_retained(&drawn(view.clone()))),
                });
            }
            link = link.filter(|link| !link.url.trim().is_empty());
        }
        if let Some(menu) = menu_on(&view) {
            return menu.ivars().links.get().then_some(menu).zip(link).map(|(m, l)| (l, m));
        }
        next = view.superview();
    }
    None
}

/// The menu on `view` that a held finger opens now: enabled, with items.
fn menu_on(view: &UIView) -> Option<Retained<NshContextMenu>> {
    view.interactions().iter().find_map(|interaction| {
        let interaction = interaction.downcast::<UIContextMenuInteraction>().ok()?;
        let delegate = interaction.delegate()?;
        let object: &objc2::runtime::AnyObject = ProtocolObject::as_ref(&*delegate);
        let menu = object.downcast_ref::<NshContextMenu>()?;
        let ivars = menu.ivars();
        (!ivars.disabled.get() && !ivars.entries.borrow().is_empty()).then(|| menu.retain())
    })
}

/// Whether a finger held at `at` (in `area`'s coordinates) opens a link's
/// menu, not a selection.
pub(crate) fn over_link_menu(area: &UIView, at: CGPoint) -> bool {
    link_at(area, at).is_some()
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
            "links" => {
                ivars
                    .links
                    .set(value.and_then(JsonValue::as_bool).unwrap_or(false));
                if self.view.window().is_some() {
                    self.view.attach();
                }
            }
            // The app closing it; the system has no way to open one.
            "open" => {
                if value.and_then(JsonValue::as_bool) == Some(false)
                    && ivars.shown.get()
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

#[cfg(test)]
mod tests {
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};

    use super::{Ending, contains, origin};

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
}
