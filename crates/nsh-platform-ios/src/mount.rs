//! Applies mount batches to UIKit views and owns the per-surface native
//! state: views, animation graph, image loads and gesture recognizers.

use std::{
    cell::{Cell, RefCell},
    ptr::NonNull,
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use block2::RcBlock;
use dispatch2::{DispatchQueue, MainThreadBound};
use nsh_core::{
    Bounds, Color, Command, EventKind, EventMask, EventPayload, GestureValues, ImageSource,
    KeyboardDismissMode, LayoutAnimation, LayoutCurve, LayoutProperty, LayoutTransition,
    MountBatch, MountItem, NodeId, PayloadValue, Points, ResizeMode, StickyCell, SubmitBehavior,
    ViewKind, ViewProps, ViewStyle,
    animation::{AnimationProp, AnimationValue},
    element::header::MenuLifetime,
    geometry::{DevicePixels, Size, point, size},
    id_table::IdTable,
    shader::ShaderRole,
    time::Instant,
};
use nsh_engine::EngineControl;
use objc2::{
    ClassType, MainThreadMarker, MainThreadOnly, Message,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
    sel,
};
use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize, CGVector};
use objc2_foundation::{NSCopying, NSString, NSValue, ns_string};
use objc2_quartz_core::{
    CAAnimation, CABasicAnimation, CALayer, CAMediaTiming, CASpringAnimation, CATransform3D,
};
use objc2_ui_kit::{
    NSObjectUIAccessibility, UIActivityIndicatorView, UIActivityIndicatorViewStyle,
    UIControlEvents, UICubicTimingParameters, UIDevice, UIGestureRecognizer,
    UIGestureRecognizerState, UINavigationController, UIPanGestureRecognizer,
    UIPinchGestureRecognizer, UIRefreshControl, UIRotationGestureRecognizer, UIScrollView,
    UIScrollViewContentInsetAdjustmentBehavior, UIScrollViewKeyboardDismissMode,
    UISpringTimingParameters, UITraitEnvironment, UIUserInterfaceIdiom, UIView, UIViewAnimating,
    UIViewAnimationOptions, UIViewControllerTransitionCoordinator,
    UIViewControllerTransitionCoordinatorContext, UIViewPropertyAnimator,
};

use crate::{
    animation::Animator,
    decor::{self, Decor},
    image::{AssetBase, DecodedImage, ImageLoader, Request},
    input::Input,
    interaction::{CoverageAnimation, coverage_animation},
    native_view::NshView,
    navigation::{ModalHost, ScreenHost, StackHost},
    press::{PressAt, PressRecognizer},
    scroll_handoff::{DragHandoff, HandoffStep},
    target::EventTarget,
    text_view::TextView,
    video::VideoHost,
    web::WebHost,
};

/// The mounter of a surface, reached on the main thread.
pub(crate) type MounterCell = MainThreadBound<RefCell<Option<Mounter>>>;
/// The mounter of one surface, shared with native callbacks.
pub(crate) type SharedMounter = Arc<MounterCell>;

enum Native {
    /// The surface root (owned by the platform).
    Root(Retained<UIView>),
    View(Retained<NshView>),
    Text(Retained<TextView>),
    /// The image itself is in [`Decor`]'s image layer.
    Image(Retained<NshView>),
    Scroll(Retained<UIScrollView>),
    Input(Box<Input>),
    Stack(Box<StackHost>),
    Screen(Box<ScreenHost>),
    Modal(Box<ModalHost>),
    HeaderItem(Retained<NshView>),
    /// Shown over the keyboard by the inputs naming it; UIKit places it.
    InputAccessory(Retained<NshView>),
    Canvas(Retained<crate::canvas::CanvasView>),
    Web(Box<WebHost>),
    Video(Box<VideoHost>),
    /// A registered native component in its container.
    Component(Box<crate::component::ComponentHost>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct InitialInputLayout {
    frame: Option<Bounds<Points>>,
    content: Option<Bounds<Points>>,
}

/// The geometry a new input receives later in this batch. Inputs are inserted
/// before layout emits their frame and content box, but UIKit may draw an
/// inserted text field immediately; creating it with this geometry keeps that
/// first draw from using zero text insets.
fn initial_input_layouts(items: &[MountItem]) -> rustc_hash::FxHashMap<NodeId, InitialInputLayout> {
    let mut inputs = rustc_hash::FxHashMap::default();
    for item in items {
        if let MountItem::Create {
            id,
            kind: ViewKind::Input,
        } = item
        {
            inputs.insert(*id, InitialInputLayout::default());
        }
    }
    if inputs.is_empty() {
        return inputs;
    }
    for item in items {
        let (id, frame, content) = match item {
            MountItem::Frame { id, frame } => (*id, Some(*frame), None),
            MountItem::InputContent { id, content } => (*id, None, Some(*content)),
            _ => continue,
        };
        if let Some(layout) = inputs.get_mut(&id) {
            layout.frame = frame.or(layout.frame);
            layout.content = content.or(layout.content);
        }
    }
    inputs
}

impl Native {
    #[inline]
    fn view(&self) -> &UIView {
        match self {
            Native::Root(v) => v,
            Native::View(v) => v,
            Native::Text(t) => t,
            Native::Image(i) => i,
            Native::Scroll(s) => s,
            Native::Input(i) => i.view(),
            Native::Stack(s) => &s.container,
            Native::Screen(s) => &s.view,
            Native::Modal(m) => &m.view,
            Native::HeaderItem(v) | Native::InputAccessory(v) => v,
            Native::Canvas(v) => v,
            Native::Web(w) => &w.view,
            Native::Video(v) => &v.view,
            Native::Component(c) => &c.container,
        }
    }

    /// The view that represents this node to UIAccessibility and UI tests
    /// (label, identifier, and accessibility focus): for `Input`, the hosted
    /// `UITextField` / `UITextView` rather than its outer wrapper.
    fn accessibility_view(&self) -> &UIView {
        match self {
            Native::Input(input) => input.editor_view(),
            _ => self.view(),
        }
    }

    /// The view as a `NshView`, for views with app touch and accessibility
    /// properties.
    fn nsh(&self) -> Option<&NshView> {
        match self {
            Native::View(v)
            | Native::Image(v)
            | Native::HeaderItem(v)
            | Native::InputAccessory(v) => Some(v),
            Native::Component(c) => Some(&c.container),
            Native::Canvas(v) => Some(v),
            Native::Text(t) => Some(t),
            Native::Stack(s) => Some(&s.container),
            Native::Screen(s) => Some(&s.view),
            Native::Modal(m) => Some(&m.view),
            Native::Web(w) => Some(&w.view),
            Native::Video(v) => Some(&v.view),
            _ => None,
        }
    }

    /// The view `ref.focus()` / `ref.blur()` move the keyboard focus to, if
    /// it is one of the app's own views: inputs, embedded native views,
    /// screens, stacks and modals keep their own keys.
    fn focus_view(&self) -> Option<&NshView> {
        match self {
            Native::View(v)
            | Native::Image(v)
            | Native::HeaderItem(v)
            | Native::InputAccessory(v) => Some(v),
            Native::Text(v) => Some(v.as_super()),
            Native::Canvas(v) => Some(v.as_super()),
            // A `focusable` component's view.
            Native::Component(c) => Some(&c.container),
            _ => None,
        }
    }

    fn kind(&self) -> decor::Kind {
        match self {
            Native::Root(_)
            | Native::View(_)
            | Native::Input(_)
            | Native::Stack(_)
            | Native::Screen(_)
            | Native::Modal(_)
            | Native::HeaderItem(_)
            | Native::InputAccessory(_)
            | Native::Canvas(_)
            | Native::Web(_)
            | Native::Video(_)
            | Native::Component(_) => decor::Kind::View,
            Native::Text(_) => decor::Kind::Text,
            Native::Image(_) => decor::Kind::Image,
            Native::Scroll(_) => decor::Kind::Scroll,
        }
    }
}

#[derive(Default)]
struct Gestures {
    press: Option<Retained<PressRecognizer>>,
    /// Reports `hover:` and the mouse events (pointers): `onMouseEnter`,
    /// `onMouseMove`, `onMouseLeave`.
    hover: Option<Retained<objc2_ui_kit::UIHoverGestureRecognizer>>,
    /// `onContextMenu`: secondary clicks (iPad pointers, Mac Catalyst's
    /// mouse).
    context: Option<Retained<objc2_ui_kit::UITapGestureRecognizer>>,
    /// `cursor`: the pointer's look.
    pointer: Option<Retained<objc2_ui_kit::UIPointerInteraction>>,
    pan: Option<Retained<UIPanGestureRecognizer>>,
    pinch: Option<Retained<UIPinchGestureRecognizer>>,
    rotation: Option<Retained<UIRotationGestureRecognizer>>,
    /// `onFileDrop`: a `UIDropInteraction` ([`crate::file_drop`]).
    file_drop: Option<Retained<objc2::runtime::AnyObject>>,
    /// `panActivation`.
    gate: Option<Retained<crate::touch::PanGate>>,
    refresh: Option<Refresh>,
}

impl Gestures {
    /// Those that follow moving fingers: the pan, the pinch and the
    /// rotation. Not the pan's gate, which also tells the engine when a view
    /// with `panActivation` may take the touches over.
    fn moving(&self) -> impl Iterator<Item = &UIGestureRecognizer> {
        let pan = self.pan.as_deref().map(|g| &**g);
        let pinch = self.pinch.as_deref().map(|g| &**g);
        let rotation = self.rotation.as_deref().map(|g| &**g);
        [pan, pinch, rotation].into_iter().flatten()
    }
}

/// The scroll view touched inside a cooperating pan. Its starting offset
/// is consumed before the panel moves, including within one continuous drag.
struct PanScroll {
    view: Retained<UIScrollView>,
    offset: f32,
    /// `onPanStart` went out: it waits for the panel to move, so scrolling
    /// alone does not start a sheet's drag (which ends editing).
    started: bool,
}

/// Pull-to-refresh. `UIRefreshControl` throws under Mac Catalyst's Mac
/// idiom, and cannot give way to the app's own indicator, so there (and
/// when the app draws its own) the pull is detected in the scroll delegate
/// and shown with a spinner (none for the app's indicator), revealed by a
/// content inset.
enum Refresh {
    Native(Retained<UIRefreshControl>),
    Custom {
        spinner: Option<Retained<UIActivityIndicatorView>>,
        refreshing: bool,
    },
}

/// Whether `refresh`, a scroll view's pull to refresh, is `control` itself
/// (not merely a control in the same place).
fn holds_refresh(refresh: Option<&Refresh>, control: &UIRefreshControl) -> bool {
    matches!(refresh, Some(Refresh::Native(held)) if std::ptr::eq(&**held, control))
}

/// A refresh control for scroll view `id`. It names its scroll view itself
/// ([`refresh_owner`]): UIKit may place it in a container of its own (iOS 26
/// under a large title), so its superview is not the scroll view.
fn refresh_control(id: NodeId, mtm: MainThreadMarker) -> Retained<UIRefreshControl> {
    let control = UIRefreshControl::new(mtm);
    control.setTag(id as isize);
    control
}

/// The scroll view refresh control `control` was made for
/// ([`refresh_control`]), wherever UIKit placed it.
pub(crate) fn refresh_owner(control: &UIRefreshControl) -> NodeId {
    control.tag() as NodeId
}

/// Lays UIKit's own content of `view` (controls, navigation bars, text
/// fields) out right to left, or left to right.
pub(crate) fn mirror(view: &UIView, rtl: bool) {
    view.setSemanticContentAttribute(if rtl {
        objc2_ui_kit::UISemanticContentAttribute::ForceRightToLeft
    } else {
        objc2_ui_kit::UISemanticContentAttribute::Unspecified
    });
}

fn mirror_native(native: &Native, rtl: bool) {
    mirror(native.view(), rtl);
    // The navigation controller (its back gesture and transitions) and bar.
    if let Native::Stack(stack) = native {
        if let Some(view) = stack.nav.view() {
            mirror(&view, rtl);
        }
        mirror(&stack.nav.navigationBar(), rtl);
    }
}

/// Whether anything under `root` reaches past `limit` points from its left
/// edge, in `root`'s space: what a scroll view's content legitimately
/// reaches sideways. A scroll view inside scrolls on its own, so what it
/// holds does not count. Stops at the first view that reaches.
fn reaches_beyond(root: &UIView, limit: CGFloat) -> bool {
    let mut pending: Vec<Retained<UIView>> = root.subviews().iter().collect();
    while let Some(view) = pending.pop() {
        let frame = view.convertRect_toView(view.bounds(), Some(root));
        if frame.origin.x + frame.size.width > limit {
            return true;
        }
        if view.downcast_ref::<UIScrollView>().is_none() {
            pending.extend(view.subviews().iter());
        }
    }
    false
}

/// The content width a vertical scroll view keeps. `reaches` says whether
/// anything inside it is wider than `viewport`; the caller asks that once the
/// batch has applied every frame, so a child that only just arrived counts —
/// a first mount sends the content size before its children's frames.
fn settled_content_width(viewport: CGFloat, content: CGFloat, reaches: bool) -> CGFloat {
    if viewport > 0.0 && content > viewport && !reaches {
        viewport
    } else {
        content
    }
}

/// The width a narrowed scroll view keeps. Its content was narrowed to the
/// viewport; the core's width comes back once something inside reaches past
/// the viewport again — a later batch widened a row, and the core sends no
/// new content size for it.
fn narrowed_width(viewport: CGFloat, core: CGFloat, reaches: bool) -> CGFloat {
    if reaches { core } else { viewport }
}

/// Whether the width judgement applies to a scroll view at all: one that
/// scrolls vertically and is not zoomed. A node switched to horizontal (or
/// given a zoom view) holds something the vertical extent never described,
/// so the width narrowed while it was vertical is stale — restoring it would
/// cut the content short.
fn still_judged(horizontal: bool, zoomable: bool) -> bool {
    !horizontal && !zoomable
}

/// Whether `view` shows inside `within`: in its window, with no view up to
/// `within` hidden or laid out at no size (a tab not selected).
fn shown_within(view: &UIView, within: &UIView) -> bool {
    if view.window().is_none() || !view.isDescendantOfView(within) {
        return false;
    }
    let chain = || {
        std::iter::successors(Some(view.retain()), |v| v.superview())
            .take_while(|v| !std::ptr::eq::<UIView>(&**v, within))
    };
    chain().all(|v| !v.isHidden())
        && nsh_core::navigation::shown_in_layout(chain().map(|v| {
            let f = v.frame();
            Bounds::new(
                point(Points(f.origin.x as f32), Points(f.origin.y as f32)),
                size(Points(f.size.width as f32), Points(f.size.height as f32)),
            )
        }))
}

/// The innermost visible subview of `view` at `point` (in `view`),
/// interaction enabled or not, honoring `pointerEvents`.
fn innermost(view: &UIView, point: CGPoint) -> Retained<UIView> {
    let box_only = view
        .downcast_ref::<NshView>()
        .is_some_and(|v| v.pointer_events() == nsh_core::PointerEvents::BoxOnly);
    if !box_only {
        let subviews = view.subviews().to_vec();
        for sub in subviews.iter().rev() {
            if sub.isHidden() || sub.alpha() <= 0.01 {
                continue;
            }
            if let Some(nsh) = sub.downcast_ref::<NshView>()
                && matches!(
                    nsh.pointer_events(),
                    nsh_core::PointerEvents::None | nsh_core::PointerEvents::BoxNone
                )
            {
                continue;
            }
            let p = view.convertPoint_toView(point, Some(sub));
            let b = sub.bounds();
            if p.x >= b.origin.x
                && p.y >= b.origin.y
                && p.x < b.origin.x + b.size.width
                && p.y < b.origin.y + b.size.height
            {
                return innermost(sub, p);
            }
        }
    }
    view.retain()
}

fn ui_insets(i: nsh_core::EdgeInsets) -> objc2_ui_kit::UIEdgeInsets {
    objc2_ui_kit::UIEdgeInsets {
        top: i.top.0 as CGFloat,
        left: i.left.0 as CGFloat,
        bottom: i.bottom.0 as CGFloat,
        right: i.right.0 as CGFloat,
    }
}

/// How the software keyboard last moved: what `LayoutCurve::Keyboard`
/// follows.
#[derive(Debug, Clone)]
pub(crate) struct KeyboardMotion {
    /// UIKit's curve (`UIKeyboardAnimationCurveUserInfoKey`): 7, a spring
    /// UIKit has no name for, while the keyboard shows or hides.
    pub(crate) curve: isize,
    /// Seconds.
    pub(crate) duration: f64,
    /// When the keyboard's notification came (`CACurrentMediaTime`).
    pub(crate) start: f64,
    /// A view UIKit moves together with the keyboard
    /// ([`crate::surface::mark_keyboard`]). From iOS 26 on the curve no longer
    /// says how the keyboard moves: UIKit still answers 7 with the spring of
    /// earlier versions.
    pub(crate) marker: Option<Retained<UIView>>,
}

impl KeyboardMotion {
    /// Easing in and out from now, over `duration` seconds.
    pub(crate) fn now(duration: f64) -> Self {
        Self {
            // UIViewAnimationCurveEaseInOut.
            curve: 0,
            duration,
            start: objc2_quartz_core::CACurrentMediaTime(),
            marker: None,
        }
    }

    /// The keyboard's own animation, while it runs. Its begin time is 0
    /// until the transaction the keyboard starts in is committed.
    fn running(&self) -> Option<Retained<CASpringAnimation>> {
        let layer = self.marker.as_ref()?.layer();
        // SAFETY: a plain getter.
        let animation = unsafe { layer.animationForKey(ns_string!("position")) }?;
        animation.downcast().ok()
    }

    /// The options of a UIKit animation on this curve.
    fn options(&self) -> UIViewAnimationOptions {
        // UIViewAnimationOptions keeps the curve in bits 16-19, where any
        // UIViewAnimationCurve fits, the keyboard's unnamed 7 included.
        UIViewAnimationOptions::from_bits_retain(((self.curve as usize) & 0xf) << 16)
            | UIViewAnimationOptions::BeginFromCurrentState
            | UIViewAnimationOptions::AllowUserInteraction
    }

    /// Runs `f`, then gives the animations it added to `view`'s layer the
    /// keyboard's spring and start, so that they keep pace with it however
    /// late they come (a batch from the engine thread arrives a frame or
    /// more after the keyboard's notification).
    fn aligned(&self, view: &UIView, f: impl FnOnce()) {
        let layer = view.layer();
        let animations = |layer: &CALayer| {
            layer
                .animationKeys()
                .map(|keys| {
                    keys.iter()
                        .filter_map(|key| {
                            // SAFETY: a key the layer just listed.
                            let animation = unsafe { layer.animationForKey(&key) }?;
                            Some((key, animation))
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        let before = animations(&layer);
        f();
        let now = objc2_quartz_core::CACurrentMediaTime();
        let running = self.running();
        let (begin, duration) = running
            .as_ref()
            .map_or((self.start, self.duration), |keyboard| {
                (keyboard.beginTime(), keyboard.duration())
            });
        // Not committed yet, the keyboard starts with what `f` added.
        let committed = begin != 0.0;
        if committed && now - begin >= duration {
            return;
        }
        let local = |time| layer.convertTime_fromLayer(time, None);
        let (begin, now) = (if committed { local(begin) } else { 0.0 }, local(now));
        for (key, animation) in animations(&layer) {
            if before
                .iter()
                .any(|(k, a)| *k == key && std::ptr::eq::<CAAnimation>(&**a, &*animation))
            {
                continue;
            }
            // Animations a layer holds are frozen: change a copy.
            // SAFETY: CAAnimation conforms to NSCopying; `copy` returns a
            // new, mutable animation of the same class.
            let copy: Retained<CAAnimation> = unsafe { objc2::msg_send![&*animation, copy] };
            if let Some(keyboard) = &running
                && let Some(spring) = copy.downcast_ref::<CASpringAnimation>()
            {
                spring.setMass(keyboard.mass());
                spring.setStiffness(keyboard.stiffness());
                spring.setDamping(keyboard.damping());
                spring.setDuration(keyboard.duration());
            }
            crate::decor::dated_back(&copy, begin, now);
            // SAFETY: an immutable Core Animation constant.
            copy.setFillMode(unsafe { objc2_quartz_core::kCAFillModeBackwards });
            layer.addAnimation_forKey(&copy, Some(&key));
        }
        crate::native_view::sync_scroll_mask(view);
    }
}

/// UIKit resizes the surface in an animation ([`Mounter::resizes`]).
struct SurfaceResize {
    /// As far as the surface reaches on the way.
    reach: CGSize,
    /// Numbers the batches that came since, for the keys of their moves.
    batches: u32,
    /// The moves of the current batch: of a position, and of a size.
    moves: Option<[SurfaceMove; 2]>,
    /// How much later than it says the surface's animation runs, in seconds.
    late_by: f64,
    /// How many frames in a row have shown `late_by` to be right.
    steady: u8,
    /// How far the surface was in the last of them.
    seen: f64,
    /// Whether `late_by` is right, or cannot be told.
    certain: bool,
    /// Runs until it is, if a batch is late ([`Mounter::follow_late`]).
    link: Option<crate::animation::Link>,
    /// The layers and keys of the moves that may still need another start:
    /// those of batches after the animation was committed, while `link` runs.
    unsettled: RefCell<Vec<(Retained<CALayer>, Retained<NSString>)>>,
    /// Whether those of the current batch do.
    late: bool,
}

/// A move along with the surface, which each layer gets a copy of.
struct SurfaceMove {
    animation: Retained<CABasicAnimation>,
    key: Retained<NSString>,
}

impl SurfaceResize {
    /// Makes the moves of a new batch after `surface`, the animation of the
    /// surface's own size: they have its curve, its time and its start (none
    /// until it is committed, which then is with this batch).
    ///
    /// What is left of the way is added to the place a view goes to, as
    /// UIKit does. The moves of all batches start with the surface, so
    /// together they keep a view on its way from the first place to the last.
    fn next_batch(&mut self, surface: &CABasicAnimation, now: f64) {
        self.batches += 1;
        let begin = match surface.beginTime() {
            0.0 => 0.0,
            begin => begin + self.late_by,
        };
        self.late = begin != 0.0 && !self.certain;
        let ends = [
            ("position", NSValue::new(CGPoint::ZERO)),
            ("bounds.size", NSValue::new(CGSize::ZERO)),
        ];
        self.moves = Some(ends.map(|(path, zero)| {
            // SAFETY: CAAnimation conforms to NSCopying; the copy is ours.
            let animation: Retained<CABasicAnimation> = unsafe { objc2::msg_send![surface, copy] };
            animation.setKeyPath(Some(&NSString::from_str(path)));
            animation.setAdditive(true);
            animation.setRemovedOnCompletion(true);
            // SAFETY: a point for a position, a size for a size; an immutable
            // Core Animation constant; UIKit's delegate is told of its own.
            unsafe {
                animation.setToValue(Some(&zero));
                animation.setFillMode(objc2_quartz_core::kCAFillModeBackwards);
                animation.setDelegate(None);
            }
            crate::decor::dated_back(&animation, begin, now);
            SurfaceMove {
                animation,
                key: NSString::from_str(&format!("{path}.surface{}", self.batches)),
            }
        }));
    }

    /// Core Animation may start an animation some milliseconds after the begin
    /// time it keeps, and decides that in the first frames. What is committed
    /// together starts together; the moves of a later batch are told here,
    /// after a probe that was late too. True once the start is certain.
    fn settle(&mut self, root: &CALayer, surface: &CABasicAnimation, now: f64) -> bool {
        /// Frames in step that make it certain.
        const STEADY: u8 = 3;
        let begin = surface.beginTime();
        if begin == 0.0 {
            return false;
        }
        if !crate::decor::can_probe(root, surface) {
            // A spring, or one turn over another, is followed as it says.
            return true;
        }
        if crate::decor::probe(root).is_none() {
            crate::decor::add_probe(root, surface, begin + self.late_by);
            return false;
        }
        let Some((ahead, at)) = crate::decor::probe_ahead(root, surface) else {
            return now - begin > surface.duration();
        };
        if ahead.abs() < 0.0005 {
            // Two frames may read the same copy.
            if at != self.seen {
                self.steady += 1;
            }
            self.seen = at;
            return self.steady == STEADY;
        }
        self.steady = 0;
        self.late_by += ahead;
        let begin = begin + self.late_by;
        crate::decor::add_probe(root, surface, begin);
        for (layer, key) in self.unsettled.borrow().iter() {
            // SAFETY: a plain getter.
            let Some(running) = (unsafe { layer.animationForKey(key) }) else {
                continue;
            };
            // SAFETY: CAAnimation conforms to NSCopying; the copy is ours.
            let moved: Retained<CAAnimation> = unsafe { objc2::msg_send![&running, copy] };
            crate::decor::dated_back(&moved, begin, now);
            layer.addAnimation_forKey(&moved, Some(key));
        }
        false
    }

    fn settled(&mut self) {
        self.certain = true;
        self.link = None;
        self.unsettled.take();
    }

    /// How long a move runs, in seconds.
    fn duration(&self) -> f64 {
        self.moves
            .as_ref()
            .map_or(0.0, |[m, _]| m.animation.duration())
    }

    /// Whether `view` can show on its way to `frame`, by where it is laid out
    /// before and after in the surface, `root`.
    fn reaches(&self, view: &UIView, root: &UIView, frame: Bounds<Points>) -> bool {
        // A covered page is laid out without being in the surface.
        let Some(parent) = view.superview().filter(|p| p.isDescendantOfView(root)) else {
            return false;
        };
        let to = CGRect::new(
            CGPoint::new(frame.origin.x.0 as CGFloat, frame.origin.y.0 as CGFloat),
            CGSize::new(
                frame.size.width.0 as CGFloat,
                frame.size.height.0 as CGFloat,
            ),
        );
        // One rectangle around both: it passes what is between them.
        let from = view.frame();
        let (x, y) = (
            from.origin.x.min(to.origin.x),
            from.origin.y.min(to.origin.y),
        );
        let end = |r: CGRect| (r.origin.x + r.size.width, r.origin.y + r.size.height);
        let ((x1, y1), (x2, y2)) = (end(from), end(to));
        let way = CGRect::new(
            CGPoint::new(x, y),
            CGSize::new(x1.max(x2) - x, y1.max(y2) - y),
        );
        let r = parent.convertRect_toView(way, Some(root));
        // What only touches it counts: an empty box may have content beside.
        r.origin.x <= self.reach.width
            && r.origin.y <= self.reach.height
            && r.origin.x + r.size.width >= 0.0
            && r.origin.y + r.size.height >= 0.0
    }

    /// Sets the frame of `view` and moves it there. `held`: its size changes
    /// at once, and this side of it (0 left, 1 right) moves.
    ///
    /// The layer gets its animations directly: an animation block of UIKit's
    /// for each view costs several times that.
    fn carry(&self, view: &UIView, frame: Bounds<Points>, held: Option<CGFloat>) {
        let layer = view.layer();
        let at = || (layer.position(), layer.bounds().size);
        let (from, from_size) = at();
        set_frame(view, frame);
        let (to, to_size) = at();
        let Some([position, size]) = &self.moves else {
            return;
        };
        let (width, height) = (
            from_size.width - to_size.width,
            from_size.height - to_size.height,
        );
        let mut off = CGPoint::new(from.x - to.x, from.y - to.y);
        if let Some(side) = held {
            // From the center to that side, and to the top.
            off.x += width * (side - 0.5);
            off.y -= height / 2.0;
        }
        let add = |m: &SurfaceMove, off: &NSValue| {
            // SAFETY: a point for a position, a size for a size.
            unsafe { m.animation.setFromValue(Some(off)) };
            layer.addAnimation_forKey(&m.animation, Some(&m.key));
            if self.late {
                let added = (layer.clone(), m.key.clone());
                self.unsettled.borrow_mut().push(added);
            }
        };
        // Frames are whole pixels: less is rounding.
        let far = |v: CGFloat| v.abs() > 0.01;
        if far(off.x) || far(off.y) {
            add(position, &NSValue::new(off));
        }
        if held.is_none() && (far(width) || far(height)) {
            add(size, &NSValue::new(CGSize::new(width, height)));
        }
    }
}

/// Where `view` is laid out in its window, as `convertRect:toView:nil` of
/// its bounds says without the layers' transforms. The keyboard is avoided
/// for where a view rests: a transform moves what is drawn, often for a
/// while (a sheet coming in as the keyboard rises moves its input by the
/// animator's frames), and measuring it mid-way would move the content up
/// by what the sheet itself is about to clear.
fn laid_out_in_window(view: &UIView) -> CGRect {
    // `center` and `bounds` are the layout's (`frame` follows the
    // transform); nsh keeps every layer's anchor at its middle.
    let offset = |v: &UIView| {
        let (center, bounds) = (v.center(), v.bounds());
        CGPoint::new(
            center.x - bounds.size.width / 2.0,
            center.y - bounds.size.height / 2.0,
        )
    };
    let size = view.bounds().size;
    let mut origin = offset(view);
    let mut parent = view.superview();
    // Up to the window, whose own place on the screen is not counted.
    while let Some(p) = parent.filter(|p| p.superview().is_some()) {
        let (at, scrolled) = (offset(&p), p.bounds().origin);
        origin.x += at.x - scrolled.x;
        origin.y += at.y - scrolled.y;
        parent = p.superview();
    }
    CGRect::new(origin, size)
}

/// Moves the content of `view` up by `shift` (through its bounds' origin,
/// so neither its frame nor a transform the app set changes) along
/// `motion`, the keyboard's.
fn set_pan(view: &UIView, shift: CGFloat, motion: &KeyboardMotion, mtm: MainThreadMarker) {
    let target = view.retain();
    let block = block2::RcBlock::new(move || {
        let mut bounds = target.bounds();
        bounds.origin.y = shift;
        target.setBounds(bounds);
    });
    motion.aligned(view, || {
        UIView::animateWithDuration_delay_options_animations_completion(
            motion.duration,
            0.0,
            motion.options(),
            &block,
            None,
            mtm,
        )
    });
}

/// `rect` with the margin an input, or its caret, keeps from the keyboard.
fn with_keyboard_margin(rect: CGRect) -> CGRect {
    let margin = 12.0;
    CGRect::new(
        CGPoint::new(rect.origin.x, rect.origin.y - margin),
        CGSize::new(rect.size.width, rect.size.height + 2.0 * margin),
    )
}

/// The part of `caret`, where it is in the text of `input`, that the box of
/// the input shows, in the coordinates of [`Input::view`]. None where the
/// input has scrolled the caret away, and for an editor's sink, whose editor
/// scrolls to the caret it draws.
fn shown_caret(input: &Input, caret: CGRect) -> Option<CGRect> {
    if input.is_sink() {
        return None;
    }
    let editor = input.editor_view();
    let caret = editor.convertRect_toView(caret, Some(input.view()));
    let shown = editor.frame();
    let top = caret.origin.y.max(shown.origin.y);
    let bottom = (caret.origin.y + caret.size.height).min(shown.origin.y + shown.size.height);
    // A line wider than its input scrolls to the caret only after the caret
    // moved past the edge.
    let right = shown.origin.x + shown.size.width - caret.size.width;
    let left = caret.origin.x.min(right).max(shown.origin.x);
    (top < bottom).then(|| {
        CGRect::new(
            CGPoint::new(left, top),
            CGSize::new(caret.size.width, bottom - top),
        )
    })
}

/// Sets the bottom inset of `scroll`'s content to `bottom` and of its
/// vertical indicator to `indicator` (the app's own insets plus the room
/// kept for the keyboard), and scrolls `reveal` (a rectangle in its
/// content) into view in one animation along `motion`, the keyboard's, so
/// that the content moves with the keyboard.
fn set_bottom_inset(
    scroll: &UIScrollView,
    bottom: CGFloat,
    indicator: CGFloat,
    reveal: Option<CGRect>,
    motion: &KeyboardMotion,
    mtm: MainThreadMarker,
) {
    let target = scroll.retain();
    let block = block2::RcBlock::new(move || {
        let scroll = &target;
        let mut inset = scroll.contentInset();
        inset.bottom = bottom;
        scroll.setContentInset(inset);
        let mut indicators = scroll.verticalScrollIndicatorInsets();
        indicators.bottom = indicator;
        scroll.setVerticalScrollIndicatorInsets(indicators);
        if let Some(rect) = reveal {
            let insets = scroll.adjustedContentInset();
            let height = scroll.bounds().size.height;
            let mut offset = scroll.contentOffset();
            let (top, bottom) = (offset.y + insets.top, offset.y + height - insets.bottom);
            let (min_y, max_y) = (rect.origin.y, rect.origin.y + rect.size.height);
            if max_y > bottom {
                offset.y += (max_y - bottom).min(min_y - top);
            } else if min_y < top {
                offset.y -= top - min_y;
            }
            let end = (scroll.contentSize().height + insets.bottom - height).max(-insets.top);
            offset.y = offset.y.clamp(-insets.top, end);
            scroll.setContentOffset(offset);
        }
    });
    motion.aligned(scroll, || {
        UIView::animateWithDuration_delay_options_animations_completion(
            motion.duration,
            0.0,
            motion.options(),
            &block,
            None,
            mtm,
        )
    });
}

fn place_spinner(spinner: &UIActivityIndicatorView, width: f32, inset: Points) {
    spinner.setCenter(CGPoint::new(
        width as CGFloat / 2.0,
        -inset.0 as CGFloat / 2.0,
    ));
}

/// Where the content of `scroll` rests below its top edge: the app's top
/// inset `base` and what UIKit adds itself (a large title's bar), without
/// the room a refresh keeps.
fn rest_top(scroll: &UIScrollView, base: CGFloat) -> CGFloat {
    scroll.adjustedContentInset().top - scroll.contentInset().top + base
}

/// The room a refreshing scroll view keeps above its content.
fn refresh_inset(s: &Slot) -> Points {
    s.behavior
        .as_deref()
        .cloned()
        .unwrap_or_default()
        .refresh_inset()
}

/// Last dynamic values written to a view's `UIView` / `CALayer` / `Decor`
/// by [`apply_dynamic`], so idle animated views skip redundant Obj-C calls.
#[derive(Default)]
struct AppliedDynamic {
    opacity: Option<u32>,
    background: Option<Color>,
    border_color: Option<Color>,
    text_color: Option<Option<Color>>,
    transform: Option<CATransform3D>,
    shader_args: Vec<(u16, AnimationValue)>,
}

/// A removed view that animates out (a layout animation's `delete`, a modal
/// UIKit dismisses) before it leaves its superview. JS releases what it
/// removes at once, so the batch that starts the animation usually deletes
/// the whole subtree too: what is deleted in it stays, drawing as it did,
/// until the animation ends. So does a page the app takes out of a stack
/// while it shows ([`LeavingPage`]).
struct Leaving {
    id: NodeId,
    view: Retained<UIView>,
    /// Tells its end from that of an earlier removal of the same view.
    run: u64,
    /// The modal it is the content of: it ends once that one is gone
    /// ([`Mounter::drop_gone_modals`]).
    modal: Option<Retained<crate::navigation::ModalController>>,
    /// The nodes deleted in it since, itself among them.
    deleted: Vec<(NodeId, Box<Slot>)>,
    /// It is a page: UIKit moves it out, and the end of that is its end.
    page: Option<LeavingPage>,
}

/// What tells the end of a removed page ([`Mounter::settle_pages`]).
struct LeavingPage {
    /// The stack that showed it, or the collapsed split: whose change may
    /// wait for a running transition.
    key: NodeId,
    nav: Retained<crate::navigation::NavController>,
    /// Its header's items, which show in the navigation bar.
    items: Vec<Retained<UIView>>,
    /// The end of a running transition settles it again.
    waits: bool,
}

/// Whose picture an image view's layer has.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pictured {
    /// None, or the placeholder's.
    Other,
    /// Its source's, also while that decodes again with other filters.
    Source,
    /// The pixel buffer's before its source, until that is ready.
    Earlier,
}

struct Slot {
    native: Native,
    style: ViewStyle,
    decor: Decor,
    applied: AppliedDynamic,
    events: EventMask,
    /// The logical parent the core inserted this node in, for hardware-key
    /// ancestry even when the native view is hosted elsewhere (a screen, a
    /// modal, a header item).
    parent: Option<NodeId>,
    /// `ViewProps::key_capture`: the rule this node mounts for its focused
    /// descendants (not only `NshView`: a scroll view has one too).
    key_capture: nsh_core::KeyCapture,
    /// `ViewProps::accessibility.state.disabled`, for capture rules.
    disabled: bool,
    /// `ViewProps::key_parent`: the logical parent of a portaled view (an
    /// overlay's native Insert is at the root, not under its app parent).
    /// `None` uses the Insert parent.
    key_parent: Option<NodeId>,
    gestures: Gestures,
    bindings: Vec<(AnimationProp, nsh_core::animation::NodeId)>,
    values: GestureValues,
    /// Values of the gesture nodes when the gesture began: pan x, pan y,
    /// pinch, rotation.
    gesture_start: [f32; 4],
    pan_scroll_handoff: bool,
    pan_scroll: Option<PanScroll>,
    /// `panActivation`: the view's own pan starts as it activates.
    pan_activation: Option<nsh_core::PanActivation>,
    /// Where the finger of the view's own pan went down (window points),
    /// for `PanEvent::origin`.
    pan_down: CGPoint,
    /// `delayLongPress` (milliseconds).
    long_press_delay: Option<f32>,
    /// A horizontal list laid out right to left: mirrored as a whole.
    mirrored: bool,
    /// A cell of such a list: mirrored back.
    in_mirrored: bool,
    /// Where a sticky cell is pinned in its scroll view's content coordinates.
    sticky_shift: (f32, f32),
    scroll_value: Option<nsh_core::animation::NodeId>,
    /// `pullValue` (vertical scroll views), with the distance it was last
    /// fed.
    pull_value: Option<nsh_core::animation::NodeId>,
    pull: CGFloat,
    /// How a scroll view scrolls (scroll views only).
    behavior: Option<Box<nsh_core::ScrollBehavior>>,
    horizontal: bool,
    /// Image to show; loaded once the frame is known.
    image: Option<ImageSource>,
    /// The load in flight for this view.
    image_key: Option<String>,
    /// Long edge in pixels of the latest requested image decode (0: natural).
    image_pixels: u32,
    /// Whether re-decoding at a larger pixel size can produce sharper pixels.
    image_can_sharpen: bool,
    /// Placeholder, blur and fade of the image.
    image_options: nsh_core::ImageOptions,
    /// The placeholder's load in flight.
    placeholder_key: Option<String>,
    /// The video poster's load in flight.
    poster_key: Option<Box<str>>,
    /// The image (not its placeholder) is shown.
    image_shown: bool,
    /// Whose picture the image view's layer has.
    pictured: Pictured,
    /// The first load of an earlier pixel buffer (its key and source): when
    /// buffers come faster than they load, it still gets to its end.
    image_earlier: Option<Box<(String, ImageSource)>>,
    /// Interaction states the core wants reported (`tailwind::state`).
    tracked: u16,
    /// Current interaction states.
    states: u16,
    /// A style was applied before: a view's first style does not transition
    /// from the defaults, as in `nsh_core`'s `transition::restyle`.
    styled: bool,
    /// Its `UIScrollEdgeElementContainerInteraction`, while it names the
    /// scroll view it floats over (`crate::scroll_edge`).
    edge_element: Option<Retained<objc2::runtime::AnyObject>>,
    /// The scroll view and edge it names, counted in `Mounter::soft_edges`.
    edge_named: Option<(NodeId, nsh_core::ScrollEdge)>,
}

impl Slot {
    /// The zoom view of a zoomable scroll view, which holds its children.
    fn zoom_view(&self) -> Option<Retained<UIView>> {
        match &self.native {
            Native::Scroll(scroll) if self.behavior.as_ref().is_some_and(|b| b.zooms()) => {
                crate::zoom::zoom_view(scroll)
            }
            _ => None,
        }
    }

    /// `centerContent`.
    fn centers(&self) -> bool {
        self.behavior.as_ref().is_some_and(|b| b.center_content)
    }

    fn new(native: Native) -> Self {
        Self {
            decor: match native {
                Native::Image(_) => Decor::for_image(),
                _ => Decor::default(),
            },
            native,
            style: ViewStyle::default(),
            events: EventMask::default(),
            parent: None,
            key_capture: nsh_core::KeyCapture::None,
            disabled: false,
            key_parent: None,
            gestures: Gestures::default(),
            bindings: Vec::new(),
            values: GestureValues::default(),
            gesture_start: [0.0; 4],
            pan_scroll_handoff: false,
            pan_scroll: None,
            pan_activation: None,
            pan_down: CGPoint::ZERO,
            long_press_delay: None,
            mirrored: false,
            in_mirrored: false,
            sticky_shift: (0.0, 0.0),
            scroll_value: None,
            pull_value: None,
            pull: 0.0,
            behavior: None,
            horizontal: false,
            image: None,
            image_key: None,
            image_pixels: 0,
            image_can_sharpen: false,
            image_options: nsh_core::ImageOptions::default(),
            placeholder_key: None,
            poster_key: None,
            image_shown: false,
            pictured: Pictured::Other,
            image_earlier: None,
            tracked: 0,
            states: 0,
            styled: false,
            applied: AppliedDynamic::default(),
            edge_element: None,
            edge_named: None,
        }
    }
}

/// The screen a stack showed when the app removed it
/// ([`Mounter::remove_hosted`]).
struct LeavingScreen {
    id: NodeId,
    /// Its `transitionShader`, unless less motion is asked for.
    shader: Option<nsh_core::NavShader>,
    animation: nsh_core::ScreenAnimation,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AnimSource {
    Batch,
    Tick,
    Gesture,
}

/// Applies mount batches to UIKit views. Main thread only.
pub(crate) struct Mounter {
    /// By node id. Ids only grow, so a `Vec` indexed by id would grow with
    /// every view the app ever made; the table frees a page of ids once its
    /// last view goes. Boxed, so a page a long-lived view keeps holds
    /// pointers rather than slots.
    views: IdTable<Box<Slot>>,
    /// The viewport the engine has laid out, which can lag UIKit's bounds.
    mounted_viewport: Size<Points>,
    /// First mounted child if it animates the backdrop, with its last
    /// eligible color. Animation frames never walk the UIKit hierarchy.
    animated_backdrop: Option<(NodeId, Option<Color>)>,
    /// The current backdrop candidate waiting for a finite native animation.
    backdrop_waiting: Option<NodeId>,
    /// Reverse index from animation node id to views that bind it.
    anim_node_views: rustc_hash::FxHashMap<nsh_core::animation::NodeId, Vec<NodeId>>,
    /// Views whose animated bindings need evaluation on the next [`Mounter::apply_animations`].
    dirty_animated: rustc_hash::FxHashSet<NodeId>,
    /// Reverse index from sticky offset animation node id to list views pinning it.
    sticky_node_lists: rustc_hash::FxHashMap<nsh_core::animation::NodeId, Vec<NodeId>>,
    /// List views whose animated sticky offset changed since the last [`Mounter::apply_animations`].
    dirty_sticky_anim: rustc_hash::FxHashSet<NodeId>,
    /// Reusable scratch buffers for [`Mounter::apply_animations`].
    anim_scratch_nodes: Vec<nsh_core::animation::NodeId>,
    anim_scratch_views: Vec<NodeId>,
    /// Active custom `ContextMenu` preview views mapped to the animation nodes
    /// updated by ticks or batches; each binding flushes once its own driving
    /// animation or snap settles (tracked via `preview_drivers_epoch`).
    preview_anim_nodes:
        rustc_hash::FxHashMap<NodeId, rustc_hash::FxHashSet<nsh_core::animation::NodeId>>,
    /// Active preview views mapped to animation nodes driven continuously by
    /// scroll/pan/transform gestures; flushed only when the gesture ends so
    /// unrelated mount batches during scrolling never snapshot per frame.
    preview_gesture_nodes:
        rustc_hash::FxHashMap<NodeId, rustc_hash::FxHashSet<nsh_core::animation::NodeId>>,
    /// Reusable scratch set of preview views that changed during [`Mounter::apply_animations`].
    preview_changed_views: rustc_hash::FxHashSet<NodeId>,
    preview_drivers_epoch: u64,
    preview_anim_scratch: nsh_core::animation::ReachScratch,
    /// Image views waiting for their frame before loading.
    pending_images: Vec<NodeId>,
    /// The display scale images were last requested at.
    image_scale: CGFloat,
    target: Retained<EventTarget>,
    animator: Animator,
    pub(crate) images: ImageLoader,
    /// `OffscreenCanvas` renders waiting for their images.
    offscreen: crate::canvas::Offscreen,
    notification_icons: crate::image::NotificationIcons,
    /// The engine's sounds and players ([`crate::audio`]).
    audio: crate::audio::Speaker,
    /// Now Playing info and remote commands ([`crate::media_session`]).
    media_session: crate::media_session::Session,
    /// What the app may reach (web view navigations check it).
    access: std::sync::Arc<nsh_engine::Access>,
    control: EngineControl,
    shared: SharedMounter,
    /// Mac Catalyst in the Mac idiom (no `UIRefreshControl`).
    mac_idiom: bool,
    /// The focused input.
    focused: Option<NodeId>,
    /// Where the focused input's caret was in its text when the scroll view
    /// around it last followed the caret ([`Mounter::follow_caret`]).
    followed_caret: Cell<Option<(NodeId, CGRect)>>,
    /// The size of the focused input after the last batch.
    focused_size: Cell<Option<(NodeId, CGSize)>>,
    /// Height of the software keyboard over the surface.
    keyboard: f32,
    /// How the keyboard last moved (`LayoutCurve::Keyboard`).
    keyboard_motion: KeyboardMotion,
    /// The scroll view given a bottom inset to clear the keyboard.
    avoiding: Option<NodeId>,
    /// The screen, modal or surface root whose content moved up to clear
    /// the keyboard (the focused input is in no scroll view), and by how
    /// much.
    panned: Option<(NodeId, CGFloat)>,
    /// The keyboard moved and the app's answer to it (a batch laying out
    /// what reads its height) may still come: the content moves once it
    /// came ([`Mounter::keyboard_settled`]).
    keyboard_pending: bool,
    /// The inputs made in the current batch with `autoFocus`, which take the
    /// focus once it is applied ([`Mounter::take_auto_focus`]).
    auto_focus: Vec<NodeId>,
    /// Where the keyboard is, for the pages of web views.
    web_keyboard: Rc<crate::web::KeyboardEdge>,
    /// Animates the frames, insertions and removals of the current batch.
    layout_animation: Option<LayoutAnimation>,
    /// The texts it, or the surface's resize, resizes
    /// ([`TextView::pin`](crate::text_view::TextView::pin)).
    pinned: RefCell<Vec<NodeId>>,
    /// How the content of a view follows its next frame
    /// (`MountItem::FrameContent`): the view, the mode and the size its
    /// children are laid out at.
    frame_content: Option<(NodeId, nsh_core::SharedResize, nsh_core::Size<Points>)>,
    /// What the views that go on with another's move
    /// (`MountItem::FrameFrom`) start their next frames in the batch with.
    carried: Vec<(NodeId, Carried)>,
    /// Numbers the moves whose content follows them, so the end of one
    /// leaves a later one running ([`Mounter::content_followed`]).
    follow_runs: Cell<u64>,
    /// How UIKit resizes the surface, while that runs ([`Mounter::resizes`]).
    /// Boxed: it is rare.
    resizing: Option<Box<SurfaceResize>>,
    /// The longest of the current batch's layout animations, in seconds
    /// with its delay: a shared-element page change lasts as long as the
    /// moves the core sent with it ([`StackHost::reconcile`]).
    batch_motion: f64,
    /// Views created by the current batch (they appear, not move).
    created: Vec<NodeId>,
    /// The inputs of them that UIKit has not laid out yet
    /// ([`Self::lay_out_new_inputs`]).
    new_inputs: Vec<NodeId>,
    /// Those of them placed without an animation, where a move the batch
    /// gives them starts: a shared element at its pair's frame.
    placed: Vec<NodeId>,
    /// The inputs whose value from JS the current batch dropped as stale:
    /// a selection JS set with it in the batch is stale too (its offsets
    /// are for the text JS had, not for what the user typed since).
    stale_values: Vec<NodeId>,
    /// The removed views whose removal animates ([`Leaving`]).
    leaving: Vec<Leaving>,
    /// The number the last of them got ([`Leaving::run`]).
    leaving_run: u64,
    /// The scroll view edges views name (`ios={{ scrollEdgeElement }}`),
    /// with how many name each: soft while any does (`crate::scroll_edge`).
    soft_edges: Vec<(NodeId, nsh_core::ScrollEdge, u32)>,
    /// Display link for JS frame requests and pending native backdrops.
    frame_link: crate::animation::Link,
    frame_requested: Cell<bool>,
    /// Parents of screens, header items and modals (which are not
    /// subviews of their parent).
    hosts: rustc_hash::FxHashMap<NodeId, NodeId>,
    /// Stacks whose screens changed in the current batch.
    dirty_stacks: Vec<NodeId>,
    /// Views whose transform went back to the identity: the stacks inside
    /// them are laid out again ([`Mounter::lay_out_untransformed`]).
    untransformed: Vec<NodeId>,
    /// A retained tab changed visibility; sync the newly visible stack.
    bottom_bar_dirty: bool,
    /// Stacks whose screens changed during a push or pop transition: they
    /// catch up when it ends (UIKit breaks transitions that start while
    /// another one is running).
    deferred_stacks: Vec<NodeId>,
    /// The orientations the root was last given, until they are applied:
    /// after the batch's pushes and pops, and after any transition under
    /// way (a turn started during a push can make UIKit cancel the push).
    orientations: Option<u8>,
    /// What it asks of the controllers around the view, with the view's
    /// earlier apps.
    asked: Option<crate::system::Asked>,
    /// What the last of them left that this one has not answered yet.
    left: crate::system::Left,
    /// Whether applying them waits for a transition to end.
    orientations_waiting: bool,
    /// Screens whose header changed in the current batch.
    dirty_headers: Vec<NodeId>,
    /// Screens whose header follows the scroll view under it
    /// (`headerBackgroundOnScroll`): checked after every batch, which may
    /// add, move or remove that scroll view.
    following_scroll: Vec<NodeId>,
    /// Modals to present or dismiss at the end of the current batch.
    dirty_modals: Vec<NodeId>,
    /// Every modal, with whether it was in the tree when last checked: a
    /// modal leaves with the subtree it is in, not when its node is
    /// released (a later batch), and comes back with it.
    modal_attached: Vec<(NodeId, bool)>,
    /// Views were inserted, removed or deleted in this batch: the modals
    /// are checked against the tree.
    tree_changed: bool,
    /// Modals the app shows that wait for a transition to end
    /// ([`navigation::transition_over`]): presented over a modal on its
    /// way out, they would go with it.
    waiting_modals: Vec<NodeId>,
    /// Modals dismissed since the last [`Mounter::finish_modals`], which a
    /// modal presented there waits for even before their transition
    /// starts.
    dismissed_now: Vec<NodeId>,
    /// Modals taken along by a dismissal under them, then hidden or
    /// deleted by the app: reported closed once that dismissal ends. With
    /// their controllers, which outlive a deleted modal's slot.
    closing_taken: Vec<(NodeId, Retained<crate::navigation::ModalController>)>,
    /// Where `asset:/` URIs of videos resolve.
    asset_base: Option<AssetBase>,
    /// Report touches to JS: on the root and on each modal's root.
    touch_trackers: Vec<(NodeId, Retained<crate::touch::TouchTracker>)>,
    /// The menus of links: one for the root view and one for each modal,
    /// once a link had one (`links_have_menus`).
    link_menus: Vec<(NodeId, Retained<crate::system_context_menu::LinkMenus>)>,
    links_have_menus: bool,
    /// Views listening to touches (the trackers run while there are any).
    touch_listeners: usize,
    /// The native gestures a JS responder keeps from taking its touches:
    /// the pans of the scroll views and the swipe back of the stacks around
    /// it.
    blocked_gestures: Vec<Retained<UIGestureRecognizer>>,
    /// Vertical scroll views whose content size arrived in this batch. Judge
    /// the final size once per view. A batch applies a scroll view's content
    /// size before the frames of the children it measures (`ScrollContent` is
    /// queued when the scroll view is, its children after it), so a size that
    /// looks too wide is only judged after the whole batch is in place.
    content_sizes: rustc_hash::FxHashSet<NodeId>,
    /// The core's width for every vertical scroll view the platform
    /// narrowed, by id. The core does not resend a content size it did not
    /// change, so a later batch that widens what such a scroll view holds has
    /// to give that width back from here.
    narrowed: Vec<(NodeId, CGFloat)>,
    /// Whether this batch moved any frame: nothing under a narrowed scroll
    /// view can have grown otherwise, so the judgement is skipped.
    frames_applied: bool,
    /// The surface lays out right to left: native controls mirror.
    rtl: bool,
    /// Sticky cells of lists, by list.
    sticky: rustc_hash::FxHashMap<NodeId, Vec<StickyCell>>,
    /// Lists whose children or sticky cells changed in this batch and need
    /// [`Mounter::front_sticky`] once the batch's items are applied.
    dirty_sticky: rustc_hash::FxHashSet<NodeId>,
    /// The native components the app registered.
    components: crate::component::Components,
    /// The component whose own views have NSH's keyboard focus
    /// ([`crate::component::NativeComponent::focus`]).
    component_focus: Option<NodeId>,
    /// The scroll views the embedding app watches, by `nativeID`
    /// ([`crate::scroll_watch`]), and those of this surface it may watch.
    scroll_watchers: crate::ScrollWatchers,
    scrolls: crate::scroll_watch::SurfaceScrolls,
    /// Selectable views (`ViewProps::selectable_view`) and their selections.
    areas: Vec<(NodeId, Retained<crate::selectable_view::AreaResponder>)>,
    /// The performance monitor, while it measures ([`Mounter::measure`]).
    fps: Option<std::rc::Rc<crate::fps::Fps>>,
    /// Shader views and the GPU device they render with.
    shaders: crate::shader::Shaders,
    /// GPU views and the display link they render on.
    gpu: crate::gpu::SurfaceGpu,
    /// The web view kept ready for the next `<webview>`.
    spare_web: std::rc::Rc<crate::web::SpareWeb>,
    /// Texts whose color transitions.
    text_colors: crate::interaction::TextColors,
    /// The `transitionShader`s of pages and dialogs.
    nav_shaders: rustc_hash::FxHashMap<NodeId, nsh_core::NavShader>,
    /// The screen each stack showed when the app removed it: the app
    /// releases it in the same batch, before [`Mounter::finish_navigation`]
    /// changes the stack.
    leaving_screens: rustc_hash::FxHashMap<NodeId, LeavingScreen>,
    /// The tint of this surface's alerts and action sheets, from its
    /// tokens ([`crate::system::alert_tint`]).
    alert_tint: Option<nsh_core::element::AdaptiveColor>,
    /// The alerts shown and not answered yet (`Command::CloseDialog`).
    dialogs: crate::system::Dialogs,
    /// `SplitView`s' splits, by their native component's node
    /// ([`crate::split`]).
    splits: rustc_hash::FxHashMap<NodeId, crate::split::SplitHost>,
    /// The app's address given to the system ([`crate::SurfaceOptions::handoff`]):
    /// `None` while the app has not opted in.
    handoff: Option<nsh_platform_apple::handoff::Activity>,
    /// The drag of a horizontal scroll view that the one around it takes
    /// on at its edges ([`crate::scroll_handoff`]).
    drag_handoff: Option<DragHandoff>,
    /// The outer scroll view gliding to where a handed-on drag ends: its
    /// animation's end ends its momentum.
    handoff_glide: Option<NodeId>,
    mtm: MainThreadMarker,
}

/// Ends the press `recognizer` follows, if it is one, without a press.
fn end_press(recognizer: &UIGestureRecognizer) {
    if recognizer.downcast_ref::<PressRecognizer>().is_some() && recognizer.isEnabled() {
        // Turning a recognizer off cancels its gesture.
        recognizer.setEnabled(false);
        recognizer.setEnabled(true);
    }
}

impl Mounter {
    pub(crate) fn new(
        mtm: MainThreadMarker,
        root: Retained<UIView>,
        engine: &nsh_engine::Engine,
        shared: SharedMounter,
        asset_base: Option<AssetBase>,
        access: std::sync::Arc<nsh_engine::Access>,
        components: crate::component::Components,
    ) -> Self {
        let control = engine.control();
        let scrolls = crate::scroll_watch::SurfaceScrolls::default();
        let target = EventTarget::new(mtm, control.clone(), shared.clone(), scrolls.clone());
        let target_for_link = target.clone();
        let shaders = crate::shader::Shaders::new(&target_for_link, &shared);
        let gpu = crate::gpu::SurfaceGpu::new(&target_for_link, &shared);
        let mut views = IdTable::new();
        root.setTag(nsh_core::ROOT_ID as isize);
        let mounted_viewport = viewport_size(root.bounds().size);
        views.insert(
            nsh_core::ROOT_ID as usize,
            Box::new(Slot::new(Native::Root(root))),
        );
        Self {
            views,
            mounted_viewport,
            animated_backdrop: None,
            backdrop_waiting: None,
            anim_node_views: rustc_hash::FxHashMap::default(),
            dirty_animated: rustc_hash::FxHashSet::default(),
            sticky_node_lists: rustc_hash::FxHashMap::default(),
            dirty_sticky_anim: rustc_hash::FxHashSet::default(),
            anim_scratch_nodes: Vec::new(),
            anim_scratch_views: Vec::new(),
            preview_anim_nodes: rustc_hash::FxHashMap::default(),
            preview_gesture_nodes: rustc_hash::FxHashMap::default(),
            preview_changed_views: rustc_hash::FxHashSet::default(),
            preview_drivers_epoch: 0,
            preview_anim_scratch: nsh_core::animation::ReachScratch::default(),
            pending_images: Vec::new(),
            image_scale: 0.0,
            animator: Animator::new(&target),
            target,
            images: ImageLoader::new(
                asset_base.clone(),
                {
                    let shared = shared.clone();
                    std::sync::Arc::new(move |event| {
                        let mtm = MainThreadMarker::new().expect("main queue");
                        if let Some(m) = shared.get(mtm).borrow_mut().as_mut() {
                            m.load_event(event);
                        }
                    })
                },
                access.clone(),
                engine.media_files(),
                engine.image_cache(),
            ),
            offscreen: Default::default(),
            notification_icons: Default::default(),
            audio: Default::default(),
            media_session: Default::default(),
            control,
            access,
            shared,
            mac_idiom: UIDevice::currentDevice(mtm).userInterfaceIdiom()
                == UIUserInterfaceIdiom::Mac,
            focused: None,
            followed_caret: Cell::new(None),
            focused_size: Cell::new(None),
            keyboard: 0.0,
            keyboard_motion: KeyboardMotion {
                start: f64::NEG_INFINITY,
                ..KeyboardMotion::now(0.25)
            },
            avoiding: None,
            panned: None,
            keyboard_pending: false,
            auto_focus: Vec::new(),
            web_keyboard: Rc::default(),
            layout_animation: None,
            pinned: RefCell::default(),
            frame_content: None,
            carried: Vec::new(),
            follow_runs: Cell::new(0),
            resizing: None,
            batch_motion: 0.0,
            created: Vec::new(),
            new_inputs: Vec::new(),
            placed: Vec::new(),
            stale_values: Vec::new(),
            leaving: Vec::new(),
            leaving_run: 0,
            soft_edges: Vec::new(),
            frame_link: crate::animation::frame_link(&target_for_link),
            frame_requested: Cell::new(false),
            shaders,
            gpu,
            spare_web: Default::default(),
            text_colors: crate::interaction::TextColors::new(&target_for_link),
            nav_shaders: rustc_hash::FxHashMap::default(),
            leaving_screens: rustc_hash::FxHashMap::default(),
            alert_tint: None,
            dialogs: Default::default(),
            hosts: Default::default(),
            dirty_stacks: Vec::new(),
            untransformed: Vec::new(),
            bottom_bar_dirty: false,
            deferred_stacks: Vec::new(),
            orientations: None,
            asked: None,
            left: Default::default(),
            orientations_waiting: false,
            dirty_headers: Vec::new(),
            following_scroll: Vec::new(),
            dirty_modals: Vec::new(),
            modal_attached: Vec::new(),
            tree_changed: false,
            waiting_modals: Vec::new(),
            dismissed_now: Vec::new(),
            closing_taken: Vec::new(),
            asset_base: asset_base.clone(),
            sticky: Default::default(),
            dirty_sticky: Default::default(),
            touch_trackers: Vec::new(),
            link_menus: Vec::new(),
            links_have_menus: false,
            touch_listeners: 0,
            blocked_gestures: Vec::new(),
            content_sizes: Default::default(),
            narrowed: Vec::new(),
            frames_applied: false,
            rtl: false,
            components,
            component_focus: None,
            scroll_watchers: crate::ScrollWatchers::default(),
            scrolls,
            areas: Vec::new(),
            fps: None,
            splits: Default::default(),
            handoff: None,
            drag_handoff: None,
            handoff_glide: None,
            mtm,
        }
    }

    /// Gives the app's addresses to the system from now on
    /// ([`crate::SurfaceOptions::handoff`]).
    pub(crate) fn hand_off(&mut self) {
        self.handoff.get_or_insert_default();
    }

    /// Asks the controllers around the view as its apps before did, with
    /// `asked`. What the last one left applies until the first batch (or the
    /// error that comes instead) says what this app wants, or gives it back.
    pub(crate) fn ask_as(&mut self, asked: crate::system::Asked) {
        self.left = asked.app_started();
        self.asked = Some(asked);
    }

    /// Gives back what the view's app before left and this one did not ask
    /// for in its first batch.
    pub(crate) fn give_back_left(&mut self) {
        if self.left == Default::default() {
            return;
        }
        let left = std::mem::take(&mut self.left);
        if left.orientations && self.orientations.is_none() {
            self.orientations = Some(0);
        }
        if let Some(asked) = self.asked.clone()
            && let Some(root) = self.ui_view(nsh_core::ROOT_ID)
        {
            if left.appearance {
                Self::with_app_appearance(&root, || asked.give_back_appearance(&root));
            }
            if left.status_bar {
                asked.give_back_status_bar(&root);
            }
        }
    }

    fn with_app_appearance(root: &UIView, apply: impl FnOnce()) {
        match root.downcast_ref::<crate::surface::RootView>() {
            Some(root) => root.with_app_appearance(apply),
            None => apply(),
        }
    }

    /// Measures the surface's frames and commits with a performance
    /// monitor ([`crate::fps`]) from now on.
    pub(crate) fn measure(&mut self) {
        if self.fps.is_some() {
            return;
        }
        let fps = crate::fps::Fps::start(self.mtm);
        fps.suspend(self.frame_link.suspended());
        self.control.set_perf_monitor(Some(fps.monitor.clone()));
        self.fps = Some(fps);
    }

    /// Stops measuring ([`Mounter::measure`]).
    fn stop_measuring(&mut self) {
        if self.fps.take().is_some() {
            self.control.set_perf_monitor(None);
        }
    }

    pub(crate) fn apply(&mut self, batch: MountBatch) {
        let start = self.fps.is_some().then(Instant::now);
        self.apply_batch(batch);
        if let (Some(fps), Some(start)) = (&self.fps, start) {
            fps.drained(start.elapsed());
        }
    }

    fn apply_batch(&mut self, batch: MountBatch) {
        self.follow_surface();
        let initial_inputs = initial_input_layouts(&batch.items);
        let previews = crate::system_context_menu::active_previews();
        if !self.modal_attached.is_empty() {
            self.keep_leaving_modals(&batch.items);
        }
        let mut animation_changed = false;
        let mut backdrop_changed = false;
        self.keep_leaving_pages(&batch.items);
        for item in batch.items {
            backdrop_changed = backdrop_changed || self.affects_backdrop(&item);
            if let Some(previews) = previews.as_ref() {
                self.mark_preview_dirty(&item, previews);
            }
            animation_changed |= self.apply_item(item, &initial_inputs, previews.as_ref());
        }
        if !self.auto_focus.is_empty() {
            self.take_auto_focus();
        }
        if !self.dirty_sticky.is_empty() {
            let mut dirty = std::mem::take(&mut self.dirty_sticky);
            for id in dirty.drain() {
                self.front_sticky(id);
            }
            self.dirty_sticky = dirty;
        }
        if let Some(animation) = self.layout_animation.take() {
            self.animate_appearing(&animation, previews.as_ref());
        }
        // A batch brings a text's new size before its new lines, which may be
        // flush with the other side.
        for id in self.pinned.take() {
            if let Some(Slot {
                native: Native::Text(text),
                ..
            }) = self.slot(id)
            {
                text.pin();
            }
        }
        self.frame_content = None;
        self.carried.clear();
        self.created.clear();
        self.new_inputs.clear();
        self.placed.clear();
        self.stale_values.clear();
        self.finish_navigation();
        self.batch_motion = 0.0;
        self.give_back_left();
        self.apply_orientations();
        if backdrop_changed {
            self.animated_backdrop = None;
            self.backdrop_waiting = None;
        }
        let mut preview_anim_updated = false;
        if animation_changed {
            preview_anim_updated = self.apply_animations(AnimSource::Batch);
        }
        self.lay_out_untransformed();
        self.shaders.moved();
        let finished_flushed = self.report_finished();
        if previews.as_ref().is_none_or(|p| !p.has_live()) {
            self.clear_preview_anim_tracking();
        } else if !finished_flushed
            && (preview_anim_updated
                || (!self.preview_anim_nodes.is_empty()
                    && self.animator.drivers_epoch() != self.preview_drivers_epoch))
        {
            self.flush_settled_preview_anim_nodes(false);
        }
        self.start_image_loads();
        for (_, area) in &self.areas {
            area.batch_applied();
        }
        self.focused_caret_moved();
        self.settle_content_sizes();
        // The app moved things: the focused input may be clear of the
        // keyboard now, or covered again. (Without focus, what moved stays
        // until the keyboard hides, to move back with it.)
        if !self.keyboard_pending && self.keyboard > 0.0 && self.focused.is_some() {
            self.pan_for_keyboard(&self.keyboard_motion.clone());
        }
        if backdrop_changed {
            self.follow_background();
        }
        if let Some(previews) = previews.as_ref() {
            previews.flush();
        }
    }

    fn mark_preview_dirty(
        &self,
        item: &MountItem,
        previews: &crate::system_context_menu::ActivePreviews,
    ) {
        match *item {
            MountItem::Appearance { .. } | MountItem::LayoutDirection { .. } => {
                previews.mark_all_dirty();
            }
            MountItem::Insert { parent, child, .. } => {
                if let Some(s) = self.slot(parent) {
                    previews.mark_view_dirty(s.native.view());
                }
                if let Some(s) = self.slot(child) {
                    previews.mark_view_dirty(s.native.view());
                }
            }
            MountItem::Remove { id }
            | MountItem::Delete { id }
            | MountItem::Frame { id, .. }
            | MountItem::ViewStyle { id, .. }
            | MountItem::Text { id, .. }
            | MountItem::Image { id, .. }
            | MountItem::ScrollConfig { id, .. }
            | MountItem::ScrollContent { id, .. }
            | MountItem::ScrollBy { id, .. }
            | MountItem::ScrollBehavior { id, .. }
            | MountItem::StickyCells { id, .. }
            | MountItem::Refreshing { id, .. }
            | MountItem::Canvas { id, .. }
            | MountItem::Shader { id, .. }
            | MountItem::GpuView { id, .. }
            | MountItem::ShaderTransition { id, .. }
            | MountItem::ShaderInput { id }
            | MountItem::AnimationBindings { id, .. }
            | MountItem::Input { id, .. }
            | MountItem::InputValue { id, .. }
            | MountItem::InputContent { id, .. }
            | MountItem::NativeProps { id, .. }
            | MountItem::Component { id, .. }
            | MountItem::ComponentPropSlots { id, .. }
            | MountItem::ComponentProps { id, .. }
            | MountItem::Command { id, .. } => {
                if let Some(s) = self.slot(id) {
                    previews.mark_view_dirty(s.native.view());
                }
            }
            MountItem::ViewProps { id, .. } => {
                if let Some(s) = self.slot(id)
                    && matches!(s.native, Native::Input(_))
                {
                    previews.mark_view_dirty(s.native.view());
                }
            }
            MountItem::TreeOrder(_)
            | MountItem::Create { .. }
            | MountItem::TrackStates { .. }
            | MountItem::ProjectStates { .. }
            | MountItem::FrameFrom { .. }
            | MountItem::FrameContent { .. }
            | MountItem::Overflow { .. }
            | MountItem::Events { .. }
            | MountItem::Keymap(_)
            | MountItem::NavShader { .. }
            | MountItem::Gestures { .. }
            | MountItem::AccessibilityLabel { .. }
            | MountItem::LayoutAnimation(_)
            | MountItem::Animation(_)
            | MountItem::Directions(_)
            | MountItem::ScreenConfig { .. }
            | MountItem::ModalConfig { .. } => {}
        }
    }

    fn affects_backdrop(&self, item: &MountItem) -> bool {
        let id = match *item {
            MountItem::Insert { parent, child, .. } => {
                if parent == nsh_core::ROOT_ID {
                    return true;
                }
                child
            }
            MountItem::Remove { id }
            | MountItem::Delete { id }
            | MountItem::Frame { id, .. }
            | MountItem::AnimationBindings { id, .. }
            | MountItem::ViewStyle { id, .. } => id,
            _ => return false,
        };
        id == nsh_core::ROOT_ID
            || self
                .slot(id)
                .is_some_and(|s| s.parent == Some(nsh_core::ROOT_ID))
    }

    /// Keep the standalone backdrop in sync with the first mounted child
    /// when it paints the whole viewport, not with overlays above it.
    fn follow_background(&mut self) {
        let Some(root) = self.slot(nsh_core::ROOT_ID) else {
            return;
        };
        let view = root.native.view();
        let Some((controller, window)) = crate::app::RootController::for_surface(view) else {
            self.animated_backdrop = None;
            self.backdrop_waiting = None;
            return;
        };
        let viewport = view.bounds().size;
        if viewport_size(viewport) != self.mounted_viewport {
            return;
        }
        let candidate = root
            .decor
            .container(view)
            .subviews()
            .iter()
            .find_map(|view| {
                let id = view.tag() as NodeId;
                let slot = self.slot(id)?;
                (slot.parent == Some(nsh_core::ROOT_ID) && std::ptr::eq(slot.native.view(), &*view))
                    .then_some((id, slot))
            });
        let mounted = candidate.is_some();
        let (color, waiting) = candidate.map_or((None, None), |(id, slot)| {
            let (color, pending) = backdrop_color(slot, viewport, &self.animator);
            (color, pending.then_some(id))
        });
        self.animated_backdrop = candidate
            .filter(|(_, slot)| {
                slot.bindings.iter().any(|(prop, _)| {
                    matches!(
                        prop,
                        AnimationProp::BackgroundColor
                            | AnimationProp::Opacity
                            | AnimationProp::Transform(_)
                    )
                })
            })
            .map(|(id, _)| (id, color));
        self.wait_for_backdrop(waiting);
        // Until the app's first view settles (none mounted yet, or one still
        // animating in), the window keeps the launch screen's color: white
        // in between would flash after a dark launch screen.
        if color.is_none() && (waiting.is_some() || !mounted) && controller.shows_launch_color() {
            return;
        }
        controller.set_backdrop(&window, color);
    }

    fn follow_animated_background(&mut self, id: NodeId, previous: Option<Color>) {
        let Some(root) = self.slot(nsh_core::ROOT_ID) else {
            return;
        };
        let view = root.native.view();
        let viewport = view.bounds().size;
        if viewport_size(viewport) != self.mounted_viewport {
            return;
        }
        let (color, pending) = self.slot(id).map_or((None, false), |slot| {
            backdrop_color(slot, viewport, &self.animator)
        });
        let owner = (color != previous)
            .then(|| crate::app::RootController::for_surface(view))
            .flatten();
        self.wait_for_backdrop(pending.then_some(id));
        if let Some((controller, window)) = owner {
            self.animated_backdrop = Some((id, color));
            controller.set_backdrop(&window, color);
        }
    }

    fn wait_for_backdrop(&mut self, candidate: Option<NodeId>) {
        if self.backdrop_waiting != candidate && candidate.is_some() {
            self.frame_link.set_running(true);
        }
        self.backdrop_waiting = candidate;
    }

    /// UIKit resizes the surface from size `from` in an animation (the device
    /// turns, an embedding app animates the surface's frame). The engine lays
    /// the app out for the new size on its own thread, outside that animation:
    /// until it ends, the frames move along with it.
    pub(crate) fn resizes(&mut self, from: CGSize) {
        let root = self.ui_view(nsh_core::ROOT_ID);
        let to = root.as_ref().map_or(from, |root| root.bounds().size);
        if let Some(root) = root {
            // Of a turn before this one.
            crate::decor::remove_probe(&root.layer());
        }
        self.resizing = Some(Box::new(SurfaceResize {
            reach: CGSize::new(from.width.max(to.width), from.height.max(to.height)),
            // The moves of a turn before this one may still run.
            batches: self.resizing.as_ref().map_or(0, |resize| resize.batches),
            moves: None,
            late_by: 0.0,
            steady: 0,
            seen: 0.0,
            link: None,
            certain: false,
            unsettled: RefCell::default(),
            late: false,
        }));
    }

    /// Has this batch keep pace with the surface's own animation, and forgets
    /// that once it is over.
    fn follow_surface(&mut self) {
        let Some(mut resize) = self.resizing.take() else {
            return;
        };
        let Some(layer) = self.ui_view(nsh_core::ROOT_ID).map(|root| root.layer()) else {
            return;
        };
        // The newest, when one turn follows another.
        let Some(surface) = crate::decor::size_animation(&layer) else {
            return;
        };
        let now = layer.convertTime_fromLayer(objc2_quartz_core::CACurrentMediaTime(), None);
        let begin = surface.beginTime();
        if begin == 0.0 || now - begin - resize.late_by < surface.duration() {
            resize.next_batch(&surface, now);
            let late = resize.late;
            self.resizing = Some(resize);
            if late {
                self.follow_late();
            }
        }
    }

    /// Whether UIKit's animation of the surface's size still waits to be
    /// committed, so that what is added now starts with it.
    pub(crate) fn surface_starts(&self) -> bool {
        self.resizing.is_some()
            && self
                .ui_view(nsh_core::ROOT_ID)
                .and_then(|root| crate::decor::size_animation(&root.layer()))
                .is_some_and(|surface| surface.beginTime() == 0.0)
    }

    /// The layout at the new size was not there in time to start with the
    /// surface ([`RootView::await_layout`](crate::surface::RootView)): finds
    /// out when that really started.
    pub(crate) fn follow_late(&mut self) {
        if let Some(resize) = &mut self.resizing
            && !resize.certain
            && resize.link.is_none()
        {
            // SAFETY: the target answers it, taking the link.
            let link = unsafe { crate::animation::Link::new(&self.target, sel!(surfaceFrame:)) };
            link.set_running(true);
            resize.link = Some(link);
        }
    }

    /// The display link of a resize whose start is not certain yet
    /// ([`SurfaceResize::settle`]).
    pub(crate) fn surface_frame(&mut self) {
        let root = self.ui_view(nsh_core::ROOT_ID).map(|root| root.layer());
        let Some(resize) = self.resizing.as_deref_mut() else {
            return;
        };
        let Some(root) = root else {
            return resize.settled();
        };
        let now = root.convertTime_fromLayer(objc2_quartz_core::CACurrentMediaTime(), None);
        if crate::decor::size_animation(&root)
            .is_none_or(|surface| resize.settle(&root, &surface, now))
        {
            crate::decor::remove_probe(&root);
            resize.settled();
        }
    }

    /// Whether a new frame of view `id` moves along with the surface's
    /// resize. A batch with layout animations of its own says that for each
    /// frame itself. What is in a scroll view is in place at once: a list
    /// moves its cells and its offset together, and UIKit would animate only
    /// the cells.
    fn follows_resize(&self, id: NodeId) -> bool {
        if self.resizing.is_none() || self.layout_animation.is_some() {
            return false;
        }
        let mut parent = self.slot(id).and_then(|s| s.parent);
        while let Some(s) = parent.and_then(|p| self.slot(p)) {
            if matches!(s.native, Native::Scroll(_)) {
                return false;
            }
            parent = s.parent;
        }
        true
    }

    /// Sets the frame of view `id` and moves it there along with the
    /// surface's resize. False when nobody would see that: nothing is set.
    ///
    /// Only the size of a box with plain paint moves. Any other is there at
    /// once, with what UIKit or the decoration lays out in it, and its left
    /// side moves: to animate all that took more time than the layout.
    fn move_with_surface(&self, id: NodeId, frame: Bounds<Points>) -> bool {
        let (Some(resize), Some(s), Some(root)) = (
            self.resizing.as_deref(),
            self.slot(id),
            self.ui_view(nsh_core::ROOT_ID),
        ) else {
            return false;
        };
        let view = s.native.view();
        if !resize.reaches(view, &root, frame) {
            return false;
        }
        let side = match &s.native {
            Native::Text(text) => text.flush_side(),
            _ => 0.0,
        };
        // Views in a line of text move from its left side themselves.
        let inline = side != 0.0 && !view.subviews().is_empty();
        let plain = !s.decor.sized(frame.size)
            && s.decor.holds_nothing()
            && !self.shaders.has(id)
            && !self.gpu.has(id);
        let grows = plain
            && match &s.native {
                Native::View(_) | Native::Text(_) => inline || !s.decor.is_bare(view),
                _ => false,
            };
        if grows && let Native::Text(text) = &s.native {
            text.pin();
            self.pinned.borrow_mut().push(id);
        }
        let held = (!grows).then_some(if inline { 0.0 } else { side });
        resize.carry(view, frame, held);
        true
    }

    pub(crate) fn resized(&mut self, viewport: Size<Points>) {
        self.mounted_viewport = viewport;
        self.follow_background();
    }

    /// Narrows the content size of a vertical scroll view to its width when
    /// nothing inside reaches past it — a stale extent left by an earlier
    /// layout makes the page pan sideways over nothing. Judged here, after
    /// the batch put every child's frame in place: a first mount sends the
    /// size before its children exist, and asking then would narrow a row
    /// that really is wider than the viewport.
    fn settle_content_sizes(&mut self) {
        let frames_applied = std::mem::take(&mut self.frames_applied);
        for id in std::mem::take(&mut self.content_sizes) {
            let mut narrowed = None;
            if let Some(slot) = self.slot(id)
                && let Native::Scroll(scroll) = &slot.native
                && still_judged(slot.horizontal, slot.zoom_view().is_some())
            {
                let viewport = scroll.bounds().size.width;
                let size = scroll.contentSize();
                let content = size.width;
                // Content that fits cannot be narrowed; walking the subtree
                // to learn that would cost the page on every batch.
                if viewport > 0.0 && content > viewport {
                    let width = settled_content_width(
                        viewport,
                        content,
                        reaches_beyond(scroll, viewport + 0.5),
                    );
                    if width != content {
                        self.target.with_discrete_scroll(|| {
                            scroll.setContentSize(CGSize::new(width, size.height));
                        });
                        narrowed = Some(content);
                    }
                }
            }
            self.narrowed.retain(|&(n, ..)| n != id);
            if let Some(width) = narrowed {
                self.narrowed.push((id, width));
            }
        }
        if frames_applied {
            self.rejudge_narrowed();
        }
    }

    /// Gives back the width the core sent once a later batch widens what a
    /// narrowed scroll view holds. The core does not resend a content size it
    /// did not change, so without this the tail stays out of reach — the bug
    /// this judgement fixes, in the other order.
    fn rejudge_narrowed(&mut self) {
        let mut i = 0;
        while i < self.narrowed.len() {
            let (id, core) = self.narrowed[i];
            let mut done = true;
            if let Some(slot) = self.slot(id)
                && let Native::Scroll(scroll) = &slot.native
                && still_judged(slot.horizontal, slot.zoom_view().is_some())
            {
                let viewport = scroll.bounds().size.width;
                let reaches = reaches_beyond(scroll, viewport + 0.5);
                let width = narrowed_width(viewport, core, reaches);
                let size = scroll.contentSize();
                if width != size.width {
                    self.target.with_discrete_scroll(|| {
                        scroll.setContentSize(CGSize::new(width, size.height));
                    });
                }
                done = width == core;
            }
            if done {
                self.narrowed.swap_remove(i);
            } else {
                i += 1;
            }
        }
    }

    /// What the batch did to the focused input's caret: an input of another
    /// size (it grew with its text) has it brought back into view, and
    /// `onCaretMove` hears where the layout put it. A caret the user moves
    /// comes through [`EventTarget::caret_moved`]; every batch comes here, so
    /// one that leaves the input as it is asks the text system nothing.
    fn focused_caret_moved(&self) {
        let Some(id) = self.focused else { return };
        let Some(Slot {
            native: Native::Input(input),
            events,
            ..
        }) = self.slot(id)
        else {
            return;
        };
        let view = input.editor_view();
        let size = Some((id, view.bounds().size));
        let resized = self.focused_size.replace(size) != size;
        let listens = events.contains(EventKind::CaretMove);
        if !resized && !listens {
            return;
        }
        view.layoutIfNeeded();
        if resized {
            self.follow_caret(id, true);
        }
        if listens
            && let Some(caret) = crate::input::caret(view)
            && crate::input::caret_changed(view, caret)
        {
            self.input_event(id, EventKind::CaretMove, EventPayload::caret(caret));
        }
    }

    /// Scrolls the scroll view around the focused input `id`, if any, to
    /// the caret when it moved in the text (the user typed or put it
    /// elsewhere) or the input was `resized` (it grew with its text). A
    /// text area scrolls to its caret itself, but one as tall as its text
    /// has nothing to scroll. A text area that scrolls only shows its text,
    /// and the caret with it, elsewhere: the page stays.
    pub(crate) fn follow_caret(&self, id: NodeId, resized: bool) {
        if self.focused != Some(id) {
            return;
        }
        let (Some(Native::Input(input)), Some((_, scroll))) =
            (self.slot(id).map(|s| &s.native), self.scroll_around(id))
        else {
            return;
        };
        let editor = input.editor_view();
        if crate::input::selects_text(editor) {
            // Either end may be the one that moves, so the page stays. It
            // follows the caret this collapses to, wherever that is.
            self.followed_caret.set(None);
            return;
        }
        let Some(caret) = crate::input::caret_in_text(editor) else {
            return;
        };
        let Some(shown) = shown_caret(input, caret) else {
            return;
        };
        let followed = Some((id, caret));
        if self.followed_caret.replace(followed) != followed || resized {
            let shown = input.view().convertRect_toView(shown, Some(&scroll));
            scroll.scrollRectToVisible_animated(with_keyboard_margin(shown), false);
        }
    }

    /// The surface's event target.
    pub(crate) fn target(&self) -> &Retained<EventTarget> {
        &self.target
    }

    /// Node `id`'s view (the root's window for the orientations;
    /// `nsh test --target ios`).
    pub(crate) fn ui_view(&self, id: NodeId) -> Option<Retained<UIView>> {
        Some(self.slot(id)?.native.view().retain())
    }

    /// Text view `id` (`None`: it is no text view).
    #[cfg(feature = "dev")]
    pub(crate) fn text_view(&self, id: NodeId) -> Option<Retained<TextView>> {
        match &self.slot(id)?.native {
            Native::Text(text) => Some(text.clone()),
            _ => None,
        }
    }

    /// How far scroll view `id` can still scroll back towards its start
    /// and on towards its end along its axis (`None`: it is no scroll
    /// view).
    #[cfg(feature = "dev")]
    pub(crate) fn scroll_room(&self, id: NodeId, horizontal: bool) -> Option<(CGFloat, CGFloat)> {
        let Native::Scroll(scroll) = &self.slot(id)?.native else {
            return None;
        };
        let inset = scroll.adjustedContentInset();
        let (offset, content, size) = (
            scroll.contentOffset(),
            scroll.contentSize(),
            scroll.bounds().size,
        );
        let (start, end) = if horizontal {
            (
                offset.x + inset.left,
                content.width + inset.right - size.width - offset.x,
            )
        } else {
            (
                offset.y + inset.top,
                content.height + inset.bottom - size.height - offset.y,
            )
        };
        Some((start.max(0.0), end.max(0.0)))
    }

    /// What the content insets of scroll view `id` keep clear at its start
    /// and its end along its axis, as UIKit adjusts them: the room kept for
    /// the keyboard and for a refresh, the app's own insets, and a large
    /// title's bar (`None`: it is no scroll view). Nothing at the sides of
    /// one that pages or snaps: its insets are room for its stops (the
    /// actions of a row that swipes open), which nothing lies over.
    #[cfg(feature = "dev")]
    pub(crate) fn scroll_insets(&self, id: NodeId, horizontal: bool) -> Option<(CGFloat, CGFloat)> {
        let slot = self.slot(id)?;
        let Native::Scroll(scroll) = &slot.native else {
            return None;
        };
        let inset = scroll.adjustedContentInset();
        let snaps = |b: &nsh_core::ScrollBehavior| b.paging || b.snaps();
        Some(if !horizontal {
            (inset.top, inset.bottom)
        } else if slot.behavior.as_deref().is_some_and(snaps) {
            (0.0, 0.0)
        } else {
            (inset.left, inset.right)
        })
    }

    /// Whether `view` is inside one of the app's component elements: the
    /// app's own view (a `TabBar` draws its `UITabBar` there), not one
    /// UIKit draws over the app.
    #[cfg(feature = "dev")]
    pub(crate) fn in_component(&self, view: &UIView) -> bool {
        self.views.iter().any(|(_, s)| match &s.native {
            Native::Component(c) => view.isDescendantOfView(&c.container),
            _ => false,
        })
    }

    /// The text input `id` holds (`None`: it is no input).
    #[cfg(feature = "dev")]
    pub(crate) fn input_text(&self, id: NodeId) -> Option<String> {
        match &self.slot(id)?.native {
            Native::Input(input) => Some(input.text()),
            _ => None,
        }
    }

    /// VoiceOver's escape gesture (or the test agent's `back`) reached the
    /// surface: while the app listens to going back (an overlay's
    /// `onCancel`, a back listener), the core hears it as the back button
    /// (the top overlay listening first). Whether it was taken.
    pub(crate) fn escape(&self) -> bool {
        if !self
            .slot(nsh_core::ROOT_ID)
            .is_some_and(|s| s.events.contains(EventKind::BackPress))
        {
            return false;
        }
        self.control
            .dispatch_event(nsh_core::ROOT_ID, EventKind::BackPress, EventPayload::None);
        true
    }

    /// Whether a native animation runs that ends by itself (not one
    /// looping forever, which no test step waits for).
    #[cfg(feature = "dev")]
    pub(crate) fn animating(&self) -> bool {
        self.animator.finishing()
    }

    #[inline]
    fn slot(&self, id: NodeId) -> Option<&Slot> {
        self.views.get(id as usize).map(Box::as_ref)
    }

    #[inline]
    fn slot_mut(&mut self, id: NodeId) -> Option<&mut Slot> {
        self.views.get_mut(id as usize).map(Box::as_mut)
    }

    /// Returns true if animation values or bindings changed.
    fn apply_item(
        &mut self,
        item: MountItem,
        initial_inputs: &rustc_hash::FxHashMap<NodeId, InitialInputLayout>,
        previews: Option<&crate::system_context_menu::ActivePreviews>,
    ) -> bool {
        match item {
            MountItem::Create { id, kind } => {
                let native = match kind {
                    ViewKind::View => Native::View(NshView::new(self.mtm)),
                    ViewKind::Text => Native::Text(TextView::new(self.mtm)),
                    ViewKind::Image => Native::Image(NshView::new(self.mtm)),
                    ViewKind::Input => {
                        let mut input = Box::new(Input::new(self.mtm, id, &self.target));
                        if let Some(initial) = initial_inputs.get(&id) {
                            if let Some(frame) = initial.frame {
                                set_frame(input.view(), frame);
                            }
                            if let Some(content) = initial.content {
                                input.set_content(content);
                            }
                        }
                        self.new_inputs.push(id);
                        Native::Input(input)
                    }
                    ViewKind::Stack => {
                        Native::Stack(Box::new(StackHost::new(self.mtm, id, self.shared.clone())))
                    }
                    ViewKind::Screen => Native::Screen(Box::new(ScreenHost::new(
                        self.mtm,
                        id,
                        self.control.clone(),
                    ))),
                    ViewKind::Modal => {
                        Native::Modal(Box::new(ModalHost::new(self.mtm, id, self.control.clone())))
                    }
                    ViewKind::HeaderItem => Native::HeaderItem(NshView::new(self.mtm)),
                    ViewKind::InputAccessory => Native::InputAccessory(NshView::new(self.mtm)),
                    ViewKind::Canvas => Native::Canvas(crate::canvas::CanvasView::new(self.mtm)),
                    ViewKind::WebView => Native::Web(Box::new(WebHost::new(
                        self.mtm,
                        id,
                        self.control.clone(),
                        self.access.clone(),
                        self.web_keyboard.clone(),
                        self.spare_web.clone(),
                        self.dialogs.clone(),
                        &self.target,
                    ))),
                    ViewKind::Native => Native::Component(Box::new(
                        crate::component::ComponentHost::new(NshView::new(self.mtm)),
                    )),
                    ViewKind::Video => Native::Video(Box::new(VideoHost::new(
                        self.mtm,
                        id,
                        self.control.clone(),
                        self.asset_base.clone(),
                    ))),
                    ViewKind::Scroll => {
                        let scroll = crate::native_view::scroll_view(self.mtm);
                        // Layout already accounts for safe areas.
                        scroll.setContentInsetAdjustmentBehavior(
                            UIScrollViewContentInsetAdjustmentBehavior::Never,
                        );
                        scroll.setAlwaysBounceVertical(true);
                        // SAFETY: the delegate (target) lives as long as the
                        // mounter, which owns the scroll view.
                        unsafe {
                            scroll.setDelegate(Some(ProtocolObject::from_ref(&*self.target)))
                        };
                        // Taps that dismiss the keyboard
                        // (`keyboardShouldPersistTaps`).
                        let tap = crate::target::keyboard_tap_recognizer(self.mtm, &self.target);
                        scroll.addGestureRecognizer(&tap);
                        // Drags handed on to a scroll view around it
                        // (`crate::scroll_handoff`), after UIKit's own move.
                        // SAFETY: the target implements `scrollPanned:` and
                        // outlives the scroll view, as for the delegate.
                        unsafe {
                            scroll
                                .panGestureRecognizer()
                                .addTarget_action(&self.target, sel!(scrollPanned:))
                        };
                        Native::Scroll(scroll)
                    }
                };
                native.view().setTag(id as isize);
                if self.rtl {
                    mirror_native(&native, true);
                }
                let modal = matches!(native, Native::Modal(_));
                self.views.insert(id as usize, Box::new(Slot::new(native)));
                if modal {
                    self.modal_attached.push((id, false));
                    if self.touch_listeners > 0 {
                        self.add_touch_tracker(id);
                    }
                    if self.links_have_menus {
                        self.add_link_menus(id);
                    }
                }
                if self.layout_animation.is_some() || self.resizing.is_some() {
                    self.created.push(id);
                }
            }
            MountItem::Insert {
                parent,
                child,
                before,
            } => {
                if let Some(s) = self.slot_mut(child) {
                    s.parent = Some(parent);
                }
                self.tree_changed = true;
                if self.insert_hosted(parent, child, before) {
                    return false;
                }
                if let Some(c) = self.views.get_mut(child as usize)
                    && let Some(i) =
                        (self.leaving.iter()).position(|l| std::ptr::eq(&*l.view, c.native.view()))
                {
                    // Back before its removal finished animating.
                    let back = self.leaving.swap_remove(i);
                    let view = c.native.view();
                    view.layer().removeAllAnimations();
                    crate::native_view::sync_scroll_mask(view);
                    if apply_dynamic(c, &self.animator, true).1 {
                        self.untransformed.push(child);
                    }
                    self.drop_deleted(back.deleted);
                }
                if let (Some(p), Some(c)) = (self.slot(parent), self.slot(child)) {
                    let zoom = p.zoom_view();
                    // A fading scroll view's content is in a holder of its
                    // own, its built-in bars above it (`set_fade`).
                    let holder = crate::native_view::fade_holder(p.native.view()).filter(|_| {
                        !(self.sticky.get(&parent))
                            .is_some_and(|cells| cells.iter().any(|c| c.pinned && c.cell == child))
                    });
                    let fading = crate::native_view::fades(p.native.view());
                    let p = zoom
                        .as_deref()
                        .or(holder.as_deref())
                        .unwrap_or(p.decor.container(p.native.view()));
                    let c = c.native.view();
                    // The view it goes below may be on the other side of
                    // the holder: on top of what goes in, then.
                    let below = before
                        .and_then(|b| self.slot(b))
                        .map(|b| b.native.view())
                        .filter(|b| {
                            !fading
                                || b.superview()
                                    .is_some_and(|s| std::ptr::eq::<UIView>(&*s, p))
                        });
                    match below {
                        Some(b) => p.insertSubview_belowSubview(c, b),
                        None => p.addSubview(c),
                    }
                }
                let mirrored = self.slot(parent).is_some_and(|p| p.mirrored);
                self.set_in_mirrored(child, mirrored);
                if self.sticky.contains_key(&parent) {
                    // New cells must not cover the pinned ones; raised once at the end of the batch.
                    self.dirty_sticky.insert(parent);
                }
            }
            MountItem::Remove { id } => {
                self.forget_preview_anim_view(id);
                if let Some(s) = self.slot_mut(id) {
                    s.parent = None;
                }
                self.tree_changed = true;
                if self.remove_hosted(id) {
                    return false;
                }
                if let Some(s) = self.slot(id) {
                    crate::native_view::cancel_ime_in(s.native.view());
                    match self.layout_animation.and_then(|a| a.delete) {
                        Some(t) => self.disappear(id, &t, previews),
                        None => s.native.view().removeFromSuperview(),
                    }
                }
            }
            MountItem::Delete { id } => {
                self.forget_preview_anim_view(id);
                // A focused view removed with its node leaves no first
                // responder; the root takes the keys back once the removal
                // is done and no other view took the focus.
                let restore = self.views.get(id as usize).and_then(|s| {
                    let view = s.native.view();
                    let was_focused =
                        view.isFirstResponder() || crate::native_view::has_focused_ime_in(view);
                    crate::native_view::cancel_ime_in(view);
                    if !was_focused {
                        return None;
                    }
                    Some((self.root_view_of(view)?, view.window()?))
                });
                // Its own removal still animates, or that of a view around it.
                let leaving = self
                    .slot(id)
                    .and_then(|s| self.leaving_around(s.native.view()));
                if leaving.is_some_and(|i| self.leaving[i].id != id) && self.modal(id).is_none() {
                    // A page or a header item stays where it shows.
                    self.hosts.remove(&id);
                } else {
                    self.remove_hosted(id);
                }
                self.tree_changed = true;
                if let Some(prev) = self.sticky.remove(&id) {
                    self.unlink_sticky_anim_nodes(id, &prev);
                }
                self.dirty_sticky.remove(&id);
                self.dirty_sticky_anim.remove(&id);
                self.split_deleted(id);
                self.target.scroll_deleted(id);
                self.scrolls.remove(&self.scroll_watchers, id);
                if let Some(i) = self.areas.iter().position(|(a, _)| *a == id) {
                    self.areas.remove(i).1.delete();
                }
                if let Some(mut s) = self.views.remove(id as usize) {
                    // The scroll view edge it named, or its own named edges,
                    // go back to their automatic style.
                    self.edges_deleted(id, s.edge_named);
                    // A modal deleted while presented (the app closed it and
                    // released it, or released its subtree without a
                    // remove) goes away too, as on Android: through its
                    // shader (from the picture held when it was removed) or
                    // with its own motion, and its close is reported once
                    // it is gone. JS releases a node it removes at once:
                    // this is how a dialog the app closes goes.
                    if let Native::Modal(modal) = &mut s.native {
                        self.modal_attached.retain(|&(m, _)| m != id);
                        self.waiting_modals.retain(|&m| m != id);
                        // Taken along by a dismissal under it: reported
                        // closed once that one ends.
                        match modal.hidden_after_taken() {
                            Some(true) => self.control.dispatch_event(
                                id,
                                EventKind::Dismiss,
                                EventPayload::None,
                            ),
                            Some(false) => self.closing_taken.push((id, modal.controller.clone())),
                            None => {}
                        }
                        let changes = modal.changes(false);
                        let at_once = changes && self.dialog_overlay(id, false);
                        // The modals over it go with it: those the app
                        // still shows come back once it is gone.
                        if changes {
                            for above in modal.modals_above() {
                                if self.modal_mut(above).is_some_and(|m| m.dismissed_under()) {
                                    self.waiting_modals.push(above);
                                }
                            }
                        }
                        if changes {
                            self.dismissed_now.push(id);
                        }
                        let control = self.control.clone();
                        let shared = self.shared.clone();
                        modal.dismiss(at_once, move || {
                            control.dispatch_event(id, EventKind::Dismiss, EventPayload::None);
                            Self::present_waiting(&shared);
                        });
                    }
                    if s.events.contains(EventKind::Touch) {
                        self.touch_listener_changed(false);
                    }
                    self.touch_trackers.retain(|(root, _)| *root != id);
                    self.link_menus.retain(|(root, _)| *root != id);
                    let earlier = s.image_earlier.as_ref().map(|e| &e.0);
                    for key in [s.image_key.as_ref(), s.placeholder_key.as_ref(), earlier]
                        .into_iter()
                        .flatten()
                    {
                        self.images.cancel(id, key);
                    }
                    self.unlink_anim_view_nodes(id, &s.bindings);
                    self.dirty_animated.remove(&id);
                    match leaving {
                        Some(i) => {
                            retire(&mut s, self.leaving[i].id == id, self.mtm);
                            self.leaving[i].deleted.push((id, s));
                        }
                        None => s.native.view().removeFromSuperview(),
                    }
                }
                let was_screen = self.shaders.draws_screen(id);
                // One that still shows draws on until it is gone
                // ([`Mounter::drop_deleted`]).
                if leaving.is_none() || was_screen {
                    self.shaders.remove(id);
                }
                if was_screen {
                    self.release_root_effect();
                }
                if leaving.is_none() {
                    self.gpu.deleted(id);
                }
                self.nav_shaders.remove(&id);
                if let Some((root, window)) = restore {
                    self.target.restore_root_focus(root, window);
                }
            }
            MountItem::FrameContent { id, resize, size } => {
                self.frame_content = Some((id, resize, size));
            }
            MountItem::FrameFrom { id, from, by } => {
                if let Some(s) = self.slot(from)
                    && let Some(mut next) = Carried::of(s.native.view(), &by)
                {
                    match self.carried.iter_mut().find(|(v, _)| *v == id) {
                        Some((_, carried)) => {
                            carried
                                .off
                                .iter_mut()
                                .zip(next.off)
                                .for_each(|(s, o)| *s += o);
                            carried.moves.append(&mut next.moves);
                        }
                        None => self.carried.push((id, next)),
                    }
                }
            }
            MountItem::Frame { id, mut frame } => {
                // It takes the place of a view on its way: it starts where
                // that one shows.
                if !self.carried.is_empty()
                    && let Some(at) = self.carried.iter().position(|&(v, _)| v == id)
                {
                    let (_, Carried { off, moves }) = self.carried.swap_remove(at);
                    frame.origin.x.0 += off[0];
                    frame.origin.y.0 += off[1];
                    frame.size.width.0 = (frame.size.width.0 + off[2]).max(0.0);
                    frame.size.height.0 = (frame.size.height.0 + off[3]).max(0.0);
                    if let Some(s) = self.slot(id) {
                        let view = s.native.view();
                        // Of its own move (the old view of a `sharedBounds`
                        // pair): UIKit would add what is left of it to the
                        // new place.
                        end_frame_animations(view);
                        for (i, a) in moves.iter().enumerate() {
                            let key = NSString::from_str(&format!("{CARRIED}{i}"));
                            view.layer().addAnimation_forKey(a, Some(&key));
                        }
                    }
                }
                // What `FrameContent` said holds for this frame alone.
                let content = self.frame_content.take_if(|(v, ..)| *v == id);
                self.frames_applied = true;
                if let Some(Slot {
                    native: Native::HeaderItem(view),
                    ..
                }) = self.slot(id)
                {
                    // The header bar positions it; only its size is ours.
                    view.set_layout_size(CGSize::new(
                        frame.size.width.0 as CGFloat,
                        frame.size.height.0 as CGFloat,
                    ));
                    return false;
                }
                if let Some(Slot {
                    native: Native::InputAccessory(view),
                    ..
                }) = self.slot(id)
                {
                    // The keyboard places it and sets its width.
                    let old = view.frame();
                    let height = frame.size.height.0 as CGFloat;
                    view.setFrame(CGRect::new(
                        old.origin,
                        CGSize::new(old.size.width.max(frame.size.width.0 as CGFloat), height),
                    ));
                    if old.size.height != height {
                        let view = Retained::into_super(view.clone());
                        for (_, slot) in self.views.iter() {
                            if let Native::Input(input) = &slot.native
                                && input.accessory() == Some(id)
                            {
                                input.set_accessory(Some(&view), true);
                            }
                        }
                    }
                    return false;
                }
                // A shared element's move clips its children, and may scale
                // them, until it ends; any other frame ends that.
                let update = self.layout_animation.and_then(|a| a.update);
                // A new view appears in its place.
                let along = self.follows_resize(id) && !self.created.contains(&id);
                if update.is_none() && self.created.contains(&id) {
                    self.placed.push(id);
                }
                if update.is_some() && !self.new_inputs.is_empty() {
                    self.lay_out_new_inputs();
                }
                let followed = self.follow_content(id, content, update.is_some());
                if let Some(s) = self.slot(id) {
                    let view = s.native.view();
                    let from = view.bounds().size;
                    let moves = match update {
                        // Views that already had a frame move; new ones appear.
                        Some(t) if !self.appears(id) && from != CGSize::ZERO => {
                            let to = CGSize::new(
                                frame.size.width.0 as CGFloat,
                                frame.size.height.0 as CGFloat,
                            );
                            if let Native::Text(text) = &s.native
                                && from != to
                            {
                                text.pin();
                                self.pinned.borrow_mut().push(id);
                            }
                            let target = view.retain();
                            // A shared element's content follows the move
                            // until it ends ([`Mounter::content_followed`]).
                            let done = followed.map(|(.., run)| {
                                let shared = self.shared.clone();
                                Rc::new(move || {
                                    let mtm = MainThreadMarker::new().expect("main");
                                    if let Some(m) = shared.get(mtm).borrow_mut().as_mut() {
                                        m.content_followed(id, run);
                                    }
                                }) as Rc<dyn Fn()>
                            });
                            let run_ms = animate(
                                &t,
                                &self.keyboard_motion,
                                view,
                                self.mtm,
                                move || set_frame(&target, frame),
                                done,
                            );
                            if let Some(previews) = previews
                                && let Some(settle) =
                                    crate::system_context_menu::animation_settle_delay(
                                        t.delay_ms,
                                        run_ms as f32,
                                    )
                            {
                                previews.mark_view_settled_after(view, settle);
                            }
                            true
                        }
                        _ => {
                            let place = || {
                                let moved = along
                                    && from != CGSize::ZERO
                                    && self.move_with_surface(id, frame);
                                if !moved {
                                    set_frame(view, frame);
                                }
                                moved
                            };
                            let mut moved = false;
                            if matches!(s.native, Native::Scroll(_)) {
                                self.target.with_discrete_scroll(|| moved = place());
                            } else {
                                moved = place();
                            }
                            if moved
                                && let (Some(previews), Some(resize)) = (previews, &self.resizing)
                                && let Some(settle) =
                                    crate::system_context_menu::animation_settle_delay(
                                        0.0,
                                        (resize.duration() * 1000.0) as f32,
                                    )
                            {
                                previews.mark_view_settled_after(view, settle);
                            }
                            // What it is decorated with has its size at once.
                            false
                        }
                    };
                    if let Some(Refresh::Custom {
                        spinner: Some(spinner),
                        ..
                    }) = &s.gestures.refresh
                    {
                        place_spinner(spinner, frame.size.width.0, refresh_inset(s));
                    }
                    if let Native::Video(video) = &s.native {
                        video.layout();
                    }
                    let image = matches!(s.native, Native::Image(_));
                    let view = view.retain();
                    if s.decor.sized(frame.size) || followed.is_some() {
                        if moves {
                            self.decorate_along(id);
                        } else {
                            self.decorate(id);
                        }
                    }
                    if let Some((nsh_core::SharedResize::Scale, size, _)) = followed
                        && let Some(s) = self.slot(id)
                    {
                        let scale = |b: CGSize| {
                            let b = nsh_core::geometry::size(
                                Points(b.width as f32),
                                Points(b.height as f32),
                            );
                            nsh_core::SharedResize::scale_to(size, b)
                        };
                        s.decor
                            .scale_content(&view, scale(from), scale(view.bounds().size));
                    }
                    // Laid out larger than it was decoded for: decoded again
                    // at the new size when the batch ends.
                    if image {
                        self.queue_sharper_image(id);
                    }
                }
                // A non-center `transformOrigin` depends on the view's bounds size.
                if let Some(s) = self.slot_mut(id)
                    && s.style.transform_origin != nsh_core::TransformOrigin::CENTER
                {
                    s.applied.transform = None;
                }
                // A bounce jumps by a quarter of the height.
                if let Some(s) = self.slot(id)
                    && let Some(a) = s
                        .style
                        .animation
                        .filter(|a| a.keyframes == nsh_core::Keyframes::Bounce)
                {
                    crate::interaction::keyframes(
                        &s.native.view().layer(),
                        Some(&a),
                        frame.size.height.0 as f64,
                    );
                }
                // The origin of the transform depends on the size.
                if let Some(s) = self.slot(id)
                    && s.style.transform_origin != nsh_core::TransformOrigin::CENTER
                {
                    s.native
                        .view()
                        .layer()
                        .setTransform(dynamic_transform(s, &self.animator));
                }
                if self.shaders.has(id) {
                    self.layout_shader(id);
                }
                self.layout_gpu(id);
            }
            MountItem::TrackStates { id, states } => self.track_states(id, states),
            MountItem::Overflow { id, extent } => {
                if let Some(view) = self.slot(id).and_then(|s| s.native.nsh()) {
                    view.set_overflow(extent.map(|e| {
                        CGRect::new(
                            CGPoint::new(e.origin.x.0 as CGFloat, e.origin.y.0 as CGFloat),
                            CGSize::new(e.size.width.0 as CGFloat, e.size.height.0 as CGFloat),
                        )
                    }));
                }
            }
            MountItem::ViewStyle { id, style } => self.set_view_style(id, *style, previews),
            MountItem::Text {
                id,
                text,
                layout,
                content,
            } => {
                // The views alone: the texts' transitions are borrowed too.
                if let Some(Slot {
                    native: Native::Text(view),
                    events,
                    style,
                    ..
                }) = self.views.get(id as usize).map(Box::as_ref)
                {
                    let links = !text.links.is_empty() || view.has_links();
                    let menus = !self.links_have_menus
                        && text
                            .links
                            .iter()
                            .any(|link| link.events.contains(EventKind::Menu));
                    let events = *events;
                    if let Some(old) = view.text() {
                        // Its color moves to the new one over the
                        // transition, drawn over the new lines.
                        self.text_colors
                            .text_changed(view, &old, &text, style, previews);
                    }
                    view.set_layout(text, layout, content);
                    // Pressable spans need the block's press recognizer.
                    if links {
                        self.set_events(id, events);
                    }
                    if menus {
                        self.give_links_menus();
                    }
                }
            }
            MountItem::Events { id, events } => self.set_events(id, events),
            MountItem::Appearance { appearance } => {
                self.left.appearance = false;
                if let Some(asked) = &self.asked
                    && let Some(root) = self.slot(nsh_core::ROOT_ID)
                {
                    let view = root.native.view();
                    Self::with_app_appearance(view, || asked.set_appearance(appearance, view));
                }
            }
            MountItem::LayoutDirection { rtl } => {
                self.rtl = rtl;
                for (_, s) in self.views.iter() {
                    mirror_native(&s.native, rtl);
                }
            }
            MountItem::Image {
                id,
                source,
                resize_mode,
                options,
            } => self.set_image(id, source, resize_mode, options),
            MountItem::ScrollConfig {
                id,
                horizontal,
                scrollbar_visible,
                scroll_value,
                pull_value,
                keyboard_dismiss,
                mirrored,
                ..
            } => {
                // A node that stops being vertical drops the width narrowed
                // while it was: the extent it holds is measured the other way.
                let vertical = self
                    .slot(id)
                    .is_some_and(|s| still_judged(horizontal, s.zoom_view().is_some()));
                if !vertical {
                    self.narrowed.retain(|&(n, ..)| n != id);
                }
                if let Some(s) = self.slot_mut(id)
                    && s.mirrored != mirrored
                {
                    s.mirrored = mirrored;
                    // A fading view's content is in its holder.
                    let holder = crate::native_view::fade_holder(s.native.view());
                    let cells: Vec<NodeId> = s
                        .native
                        .view()
                        .subviews()
                        .iter()
                        .chain(holder.iter().flat_map(|h| h.subviews().to_vec()))
                        .map(|v| v.tag() as NodeId)
                        .collect();
                    if let Some(s) = self.views.get_mut(id as usize)
                        && apply_dynamic(s, &self.animator, true).1
                    {
                        self.untransformed.push(id);
                    }
                    for cell in cells {
                        self.set_in_mirrored(cell, mirrored);
                    }
                }
                if let Some(s) = self.slot_mut(id)
                    && let Native::Scroll(scroll) = &s.native
                {
                    scroll.setKeyboardDismissMode(match keyboard_dismiss {
                        KeyboardDismissMode::None => UIScrollViewKeyboardDismissMode::None,
                        KeyboardDismissMode::OnDrag => UIScrollViewKeyboardDismissMode::OnDrag,
                        KeyboardDismissMode::Interactive => {
                            UIScrollViewKeyboardDismissMode::Interactive
                        }
                    });
                    let bounces = s.behavior.as_ref().is_none_or(|b| b.bounces);
                    scroll.setAlwaysBounceVertical(bounces && !horizontal);
                    scroll.setAlwaysBounceHorizontal(bounces && horizontal);
                    scroll.setShowsVerticalScrollIndicator(scrollbar_visible && !horizontal);
                    scroll.setShowsHorizontalScrollIndicator(scrollbar_visible && horizontal);
                    s.horizontal = horizontal;
                    s.scroll_value = scroll_value;
                    s.pull_value = pull_value.filter(|_| !horizontal);
                }
                // The axis and the mirroring the edges fade along.
                self.sync_fade(id);
            }
            MountItem::ScrollContent { id, size } => {
                if let Some(
                    s @ Slot {
                        native: Native::Scroll(scroll),
                        ..
                    },
                ) = self.slot(id)
                {
                    let size = CGSize::new(size.width.0 as CGFloat, size.height.0 as CGFloat);
                    let vertical = still_judged(s.horizontal, s.zoom_view().is_some());
                    self.target.with_discrete_scroll(|| match s.zoom_view() {
                        Some(zoom) => crate::zoom::layout(scroll, &zoom, size, s.centers()),
                        None => scroll.setContentSize(size),
                    });
                    if vertical {
                        self.content_sizes.insert(id);
                    }
                    self.scrolls.resized(id);
                }
            }
            MountItem::ScrollBy { id, dx, dy } => {
                if let Some(Slot {
                    native: Native::Scroll(scroll),
                    ..
                }) = self.slot(id)
                {
                    self.target.scroll_applied(id);
                    let o = scroll.contentOffset();
                    self.target.with_discrete_scroll(|| {
                        scroll.setContentOffset(CGPoint::new(
                            o.x + dx.0 as CGFloat,
                            o.y + dy.0 as CGFloat,
                        ));
                    });
                }
            }
            MountItem::StickyCells { id, cells } => {
                let prev = self.sticky.remove(&id).unwrap_or_default();
                self.unlink_sticky_anim_nodes(id, &prev);
                for old in prev {
                    if !cells.iter().any(|c| c.cell == old.cell)
                        && let Some(s) = self.views.get_mut(old.cell as usize)
                    {
                        s.sticky_shift = (0.0, 0.0);
                        write_dynamic_transform(s, &self.animator);
                    }
                }
                self.dirty_sticky_anim.remove(&id);
                if !cells.is_empty() {
                    self.link_sticky_anim_nodes(id, &cells);
                    self.sticky.insert(id, cells);
                    self.dirty_sticky.insert(id);
                    self.pin_sticky(id);
                }
                // A built-in bar that came or went leaves the faded content
                // or joins it.
                self.sync_fade(id);
            }
            MountItem::ScrollBehavior { id, behavior } => {
                let mtm = self.mtm;
                let mut pinch = None;
                let target = self.target.clone();
                if let Some(s) = self.slot_mut(id)
                    && let Native::Scroll(scroll) = &s.native
                {
                    let b = &behavior;
                    // Native paging pages by the viewport; other snapping is
                    // done when a drag ends (`snap_target`).
                    scroll.setPagingEnabled(b.paging && !b.snaps());
                    let rate = if b.deceleration > 0.0 {
                        b.deceleration
                    } else if b.snaps() {
                        0.99
                    } else {
                        0.998
                    };
                    scroll.setDecelerationRate(rate as CGFloat);
                    scroll.setScrollEnabled(b.enabled);
                    scroll.setBounces(b.bounces);
                    scroll.setScrollsToTop(b.scrolls_to_top);
                    scroll.setAlwaysBounceVertical(b.bounces && !s.horizontal);
                    scroll.setAlwaysBounceHorizontal(b.bounces && s.horizontal);
                    // The keyboard and refreshing add to the content inset.
                    let old = ui_insets(
                        s.behavior
                            .as_ref()
                            .map(|b| b.content_inset)
                            .unwrap_or_default(),
                    );
                    let new = ui_insets(b.content_inset);
                    let mut inset = scroll.contentInset();
                    inset.top += new.top - old.top;
                    if let Some(Refresh::Custom {
                        refreshing: true, ..
                    }) = s.gestures.refresh
                    {
                        inset.top += (b.refresh_inset().0 - refresh_inset(s).0) as CGFloat;
                    }
                    inset.left += new.left - old.left;
                    inset.bottom += new.bottom - old.bottom;
                    inset.right += new.right - old.right;
                    // UIKit keeps the offset when the inset changes: content
                    // resting at its start would end up under the new inset
                    // (a page's first rows under a header it scrolls under),
                    // or short of it. It rests at the new start instead, on
                    // either axis: a strip keeps the room above its cards.
                    let start = |scroll: &UIScrollView| {
                        let inset = scroll.adjustedContentInset();
                        CGPoint::new(-inset.left, -inset.top)
                    };
                    let (at, rest) = (scroll.contentOffset(), start(scroll));
                    // UIKit rounds an offset to whole pixels.
                    let still = !scroll.isDragging();
                    let left = still && at.x <= rest.x + 0.5;
                    let top = still && at.y <= rest.y + 0.5;
                    target.with_discrete_scroll(|| scroll.setContentInset(inset));
                    let (at, rest) = (scroll.contentOffset(), start(scroll));
                    let offset = CGPoint::new(
                        if left { rest.x } else { at.x },
                        if top { rest.y } else { at.y },
                    );
                    if offset != at {
                        target.with_discrete_scroll(|| scroll.setContentOffset(offset));
                    }
                    // The indicators' insets by the same change, keeping the
                    // keyboard's room (`set_bottom_inset`) in the bottom one.
                    let old = ui_insets(
                        s.behavior
                            .as_ref()
                            .map(|b| b.scrollbar_inset)
                            .unwrap_or_default(),
                    );
                    let new = ui_insets(b.scrollbar_inset);
                    let moved = |mut i: objc2_ui_kit::UIEdgeInsets| {
                        i.top += new.top - old.top;
                        i.left += new.left - old.left;
                        i.bottom += new.bottom - old.bottom;
                        i.right += new.right - old.right;
                        i
                    };
                    scroll.setVerticalScrollIndicatorInsets(moved(
                        scroll.verticalScrollIndicatorInsets(),
                    ));
                    scroll.setHorizontalScrollIndicatorInsets(moved(
                        scroll.horizontalScrollIndicatorInsets(),
                    ));
                    // Zooming (UIKit asks the delegate for the zoom view).
                    scroll.setMinimumZoomScale(b.min_zoom as CGFloat);
                    scroll.setMaximumZoomScale(b.max_zoom.max(b.min_zoom) as CGFloat);
                    scroll.setBouncesZoom(b.bounces_zoom);
                    if b.zooms() != crate::zoom::zoom_view(scroll).is_some() {
                        // The content moves between the scroll view and its
                        // zoom view: out of a fade's holder first.
                        crate::native_view::pause_fade(scroll);
                    }
                    let zoom = crate::zoom::set_zoomable(scroll, b.zooms(), mtm);
                    pinch = scroll.pinchGestureRecognizer().map(|p| (p, b.pinch));
                    let center = b.center_content;
                    s.behavior = Some(behavior);
                    if let Some(zoom) = zoom {
                        crate::zoom::layout(scroll, &zoom, zoom.bounds().size, center);
                    }
                }
                if let Some((pinch, on)) = pinch {
                    self.enable_gesture(&pinch, on);
                }
                self.sync_fade(id);
                self.sync_refresh(id);
            }
            MountItem::Refreshing { id, refreshing } => self.set_refreshing(id, refreshing),
            MountItem::Canvas { id, drawing } => self.set_drawing(id, drawing),
            MountItem::ShaderTransition {
                id,
                duration,
                reverse,
            } => {
                self.shaders.start_transition(id, duration, reverse);
            }
            MountItem::ShaderInput { id } => self.shaders.input_changed(id),
            MountItem::NavShader { id, shader } => match shader {
                Some(shader) => {
                    self.nav_shaders.insert(id, shader);
                }
                None => {
                    self.nav_shaders.remove(&id);
                }
            },
            MountItem::GpuView { id, source } => {
                let scale = self.display_scale();
                if let Some(s) = self.views.get(id as usize) {
                    self.gpu.set(id, s.native.view(), &s.style, scale, source);
                    // Bindings that came before it, for the new renderer.
                    self.gpu.rebound(id, &s.bindings, &self.animator);
                }
            }
            MountItem::Shader { id, layer } => {
                let scale = self.display_scale();
                let was_screen = self.shaders.draws_screen(id);
                let role = layer.as_ref().map(|l| l.role);
                let mounted = layer.is_some();
                let screen = matches!(
                    role,
                    Some(ShaderRole::Screen | ShaderRole::ScreenTransition)
                );
                // The children it draws: its own (an effect's or a
                // transition's), or the root's (a screen's).
                let own = matches!(role, Some(ShaderRole::Effect | ShaderRole::Transition));
                let mut children = None;
                if let Some(s) = self.slot_mut(id) {
                    let view = s.native.view().retain();
                    children = s.decor.set_effect(&view, own);
                }
                let host = if screen {
                    let root = self.slot_mut(nsh_core::ROOT_ID);
                    root.map(|r| {
                        let view = r.native.view().retain();
                        children = r.decor.set_effect(&view, true);
                        view
                    })
                } else {
                    self.slot(id).map(|s| s.native.view().retain())
                };
                if let (Some(s), Some(host)) = (self.views.get(id as usize), host) {
                    self.shaders
                        .set(id, &host, children, &s.style, scale, layer);
                    // No GPU: the app hears it (`shadersAvailable()`); the
                    // engine takes the first report only.
                    if mounted && self.shaders.without_device() {
                        self.control.shaders_unavailable();
                    }
                }
                if was_screen && !screen {
                    self.release_root_effect();
                }
                // Bindings that came before it.
                self.push_shader_args(id);
            }
            MountItem::AnimationBindings { id, bindings } => {
                let old = self
                    .slot_mut(id)
                    .map(|s| std::mem::replace(&mut s.bindings, bindings));
                if let Some(old) = old {
                    self.forget_preview_anim_view(id);
                    // Properties no longer animated fall back to the static style.
                    self.unlink_anim_view_nodes(id, &old);
                    if let Some(s) = self.views.get(id as usize) {
                        for &(_, node) in &s.bindings {
                            let views = self.anim_node_views.entry(node).or_default();
                            if !views.contains(&id) {
                                views.push(id);
                            }
                        }
                    }
                    self.dirty_animated.remove(&id);
                    // An animated background changes how the shadow is drawn.
                    self.decorate(id);
                    // Bound values apply now too (a canvas reads them when
                    // it draws next).
                    if let Some(s) = self.views.get_mut(id as usize)
                        && apply_dynamic(s, &self.animator, true).1
                    {
                        self.untransformed.push(id);
                    }
                    self.push_shader_args(id);
                    // A component gets what is bound again.
                    if let Some(s) = self.views.get_mut(id as usize)
                        && let Native::Component(host) = &mut s.native
                    {
                        host.forget();
                        host.push(&s.bindings, &self.animator);
                    }
                    // A GPU view's renderer too.
                    if let Some(s) = self.views.get(id as usize) {
                        self.gpu.rebound(id, &s.bindings, &self.animator);
                    }
                    return true;
                }
            }
            MountItem::Gestures { id, values } => {
                if let Some(s) = self.slot_mut(id) {
                    s.values = values;
                    let events = s.events;
                    self.set_events(id, events);
                }
            }
            MountItem::ViewProps { id, props } => self.set_view_props(id, *props),
            MountItem::AccessibilityLabel { id, label } => self.set_accessibility_label(id, label),
            MountItem::LayoutAnimation(animation) => {
                let longest = [animation.create, animation.update, animation.delete]
                    .into_iter()
                    .flatten()
                    .map(|t| (t.delay_ms.max(0.0) + t.run_ms()) as f64 / 1000.0)
                    .fold(0.0, f64::max);
                self.batch_motion = self.batch_motion.max(longest);
                self.layout_animation = Some(animation);
            }
            MountItem::ScreenConfig { id, config } => {
                // Found before the screen is borrowed; it lives on a page
                // below, already mounted.
                let zoom = config.zoom_source.and_then(|s| self.ui_view(s));
                if let Some(Slot {
                    native: Native::Screen(screen),
                    ..
                }) = self.slot_mut(id)
                {
                    let hides = config.hides_bottom_bar_when_pushed;
                    screen.config = *config;
                    // Before the push that shows it: `willShow` reads this the
                    // moment the screen goes on the stack.
                    screen.set_hides_bottom_bar(hides);
                    screen.set_zoom_source(zoom.as_deref());
                    self.dirty_headers.push(id);
                    if let Some(&stack) = self.hosts.get(&id) {
                        self.dirty_stacks.push(stack);
                    }
                }
            }
            MountItem::NativeProps { id, props } => self.set_native_props(id, props),
            MountItem::ModalConfig { id, config } => {
                if let Some(Slot {
                    native: Native::Modal(modal),
                    ..
                }) = self.slot_mut(id)
                {
                    modal.configure(config);
                }
            }
            MountItem::Animation(op) => {
                self.animator.apply(op);
                return true;
            }
            MountItem::Input { id, config } => {
                let (target, mtm) = (self.target.clone(), self.mtm);
                let accessory = config.accessory.and_then(|a| match self.slot(a) {
                    Some(Slot {
                        native: Native::InputAccessory(v),
                        ..
                    }) => Some(Retained::into_super(v.clone())),
                    _ => None,
                });
                if let Some(Slot {
                    native: Native::Input(input),
                    ..
                }) = self.slot_mut(id)
                {
                    let asks_focus = input.configure(*config, &target, mtm);
                    input.set_accessory(accessory.as_deref(), false);
                    if asks_focus {
                        self.auto_focus.push(id);
                    }
                }
            }
            MountItem::InputValue { id, text, count } => {
                let stale = match self.slot_mut(id) {
                    Some(Slot {
                        native: Native::Input(input),
                        ..
                    }) => input.set_value(&text, count),
                    _ => false,
                };
                if stale {
                    self.stale_values.push(id);
                }
            }
            MountItem::InputContent { id, content } => {
                if let Some(Slot {
                    native: Native::Input(input),
                    ..
                }) = self.slot_mut(id)
                {
                    input.set_content(content);
                }
            }
            MountItem::Component { id, name }
                if &*name == nsh_core::platform::SPLIT_VIEW_COMPONENT =>
            {
                // NSH's own split: the mounter keeps it, as it does stacks.
                let split = crate::split::SplitHost::new(self.mtm, id, self.shared.clone());
                if let Some(Slot {
                    native: Native::Component(host),
                    ..
                }) = self.slot_mut(id)
                {
                    host.attach(Box::new(SplitHolder(split.holder.clone())));
                }
                self.splits.insert(id, split);
            }
            MountItem::Component { id, name } => {
                let container = match self.slot(id) {
                    Some(Slot {
                        native: Native::Component(host),
                        ..
                    }) => Some(host.container.clone()),
                    _ => None,
                };
                let made = container.and_then(|container| {
                    self.components.make(&name, id, &self.control, &container)
                });
                if let (
                    Some(component),
                    Some(Slot {
                        native: Native::Component(host),
                        ..
                    }),
                ) = (made, self.slot_mut(id))
                {
                    host.attach(component);
                }
                // Bindings may have come first: the new component gets them.
                if let Some(s) = self.views.get_mut(id as usize)
                    && let Native::Component(host) = &mut s.native
                {
                    host.forget();
                    host.push(&s.bindings, &self.animator);
                }
            }
            MountItem::ComponentPropSlots { id, names } => {
                if !self.gpu.prop_slots(id, &names)
                    && let Some(Slot {
                        native: Native::Component(host),
                        ..
                    }) = self.slot_mut(id)
                {
                    host.bound.slots = names;
                    host.forget();
                }
                if self.slot(id).is_some_and(|s| !s.bindings.is_empty()) {
                    self.dirty_animated.insert(id);
                    return true;
                }
            }
            MountItem::ComponentProps { id, props } if self.splits.contains_key(&id) => {
                if let Some(split) = self.splits.get_mut(&id) {
                    for (name, value) in &props {
                        split.set_prop(name, value.as_ref());
                    }
                }
            }
            MountItem::ComponentProps { id, props } => {
                if !self.gpu.props(id, &props)
                    && let Some(Slot {
                        native: Native::Component(host),
                        ..
                    }) = self.slot_mut(id)
                    && let Some(component) = host.component.as_mut()
                {
                    for (name, value) in &props {
                        component.set_prop(name, value.as_ref());
                    }
                }
            }
            MountItem::Command { id, command } => self.command(id, command),
            // Hardware keyboards' shortcuts are not matched yet.
            MountItem::Keymap(keymap) => self.target.keymap().set(keymap),
            MountItem::TreeOrder(_)
            | MountItem::ProjectStates { .. }
            | MountItem::Directions(_) => {}
        }
        false
    }

    /// Gives the inputs the batch made with `autoFocus` the focus. UIKit
    /// scrolls to a field as it takes the focus, to where the field is at
    /// that moment, and the frames around a new input may come after its
    /// configuration: in the middle of the batch a list would scroll away
    /// from the field (#9182).
    #[cold]
    #[inline(never)]
    fn take_auto_focus(&mut self) {
        for id in std::mem::take(&mut self.auto_focus) {
            if let Some(Slot {
                native: Native::Input(input),
                ..
            }) = self.slot(id)
            {
                crate::input::auto_focus_now(input.editor_view());
            }
        }
    }

    fn command(&mut self, id: NodeId, command: Command) {
        // What the app asks for in the batch comes after `autoFocus`, and
        // wins: a `focus()` or a selection elsewhere, a scroll to a place.
        // The core sends commands after the frames.
        if !self.auto_focus.is_empty() {
            self.take_auto_focus();
        }
        if let Command::Native { name, args } = &command {
            if let Some(Slot {
                native: Native::Component(host),
                ..
            }) = self.slot_mut(id)
                && let Some(component) = host.component.as_mut()
            {
                component.command(name, args);
            }
            return;
        }
        if let Command::ClearSelection = command {
            let within = |mut inner: NodeId, outer: NodeId| loop {
                if inner == outer {
                    return true;
                }
                match self.slot(inner).and_then(|s| s.parent) {
                    Some(parent) => inner = parent,
                    None => return false,
                }
            };
            for (area_id, area) in &self.areas {
                if within(*area_id, id) || within(id, *area_id) {
                    area.clear();
                }
            }
            return;
        }
        if let Command::SelectAll = command {
            // The outermost selectable view `id` is or is inside, as a
            // press selects in it.
            let mut area = None;
            let mut at = Some(id);
            while let Some(node) = at {
                if let Some((_, responder)) = self.areas.iter().find(|(a, _)| *a == node) {
                    area = Some(responder);
                }
                at = self.slot(node).and_then(|s| s.parent);
            }
            if let Some(responder) = area {
                responder.select_everything();
            }
            return;
        }
        if let Command::CommitComposition = command {
            if let Some(Slot {
                native: Native::Input(input),
                ..
            }) = self.slot_mut(id)
                && let Some(change) = input.commit_composition()
            {
                self.composition_changed(id, change);
            }
            return;
        }
        // A selection JS set with a value the input dropped as stale.
        if matches!(command, Command::SetSelection { .. }) && self.stale_values.contains(&id) {
            return;
        }
        let Some(s) = self.slot(id) else { return };
        match (command, &s.native) {
            (
                c @ (Command::Reload
                | Command::GoBack
                | Command::GoForward
                | Command::StopLoading
                | Command::Evaluate { .. }
                | Command::CancelEvaluate { .. }
                | Command::InjectJavaScript(_)
                | Command::PostMessage(_)
                | Command::Load(_)),
                Native::Web(web),
            ) => web.command(&c),
            (Command::WebViewRequest(request), Native::Web(web)) => web.web_request(&request),
            (Command::Seek(seconds), Native::Video(video)) => video.seek(seconds),
            (Command::Focus | Command::FocusInPlace, Native::Input(input)) => {
                crate::input::take_asked_focus(input.editor_view());
                crate::keyboard::request_focus(input.editor_view());
            }
            (Command::Blur, Native::Input(input)) => {
                input.editor_view().resignFirstResponder();
            }
            (Command::Focus, Native::Web(web)) => web.focus(),
            (Command::Blur, Native::Web(web)) => web.blur(),
            // `ref.focus()` / `ref.blur()` on a view that is not an input:
            // the keyboard focus moves to it as Tab does, if it is a stop.
            (Command::Focus | Command::FocusInPlace, native) if id != nsh_core::ROOT_ID => {
                if let Some(view) = native.focus_view()
                    && view.becomeFirstResponder()
                {
                    crate::keyboard::request_focus(view);
                }
            }
            (Command::Blur, native) if id != nsh_core::ROOT_ID => {
                if let Some(view) = native.focus_view() {
                    if let Some(nsh_view) = view.downcast_ref::<NshView>() {
                        nsh_view.resign_focus();
                    } else {
                        view.resignFirstResponder();
                    }
                }
            }
            // On the root: whatever is focused, also in the modals this
            // surface presents (UIKit hosts them outside the root view). Not
            // the window's: that is the embedding app's too.
            (Command::Blur, native) if id == nsh_core::ROOT_ID => {
                native.view().endEditing(true);
                for (_, slot) in self.views.iter() {
                    if let Native::Modal(modal) = &slot.native
                        && modal.presented
                    {
                        modal.view.endEditing(true);
                    }
                }
                self.restore_root_focus();
            }
            (Command::ScrollTo { x, y, animated }, Native::Scroll(scroll)) => {
                let inset = scroll.adjustedContentInset();
                let size = scroll.contentSize();
                let bounds = scroll.bounds().size;
                let max_x = (size.width + inset.right - bounds.width).max(-inset.left);
                let max_y = (size.height + inset.bottom - bounds.height).max(-inset.top);
                let mut offset = CGPoint::new(
                    (x.0 as CGFloat).clamp(-inset.left, max_x),
                    (y.0 as CGFloat).clamp(-inset.top, max_y),
                );
                // Zoomable content goes to both; any other view along its
                // axis, keeping the inset beside its content.
                if s.zoom_view().is_none() {
                    let at = scroll.contentOffset();
                    if s.horizontal {
                        offset.y = at.y;
                    } else {
                        offset.x = at.x;
                    }
                }
                self.target.scroll_applied(id);
                self.target.set_offset(scroll, offset, animated);
            }
            (Command::ScrollTo { y, animated, .. }, Native::Input(input)) => {
                input.scroll_to(y, animated);
            }
            (
                Command::ZoomTo {
                    scale,
                    center,
                    animated,
                },
                Native::Scroll(scroll),
            ) => {
                if let Some(zoom) = crate::zoom::zoom_view(scroll) {
                    let center = center.map(|c| (c.x.0, c.y.0));
                    let shared = self.shared.clone();
                    crate::zoom::zoom_to(scroll, &zoom, scale, center, animated, move |scale| {
                        Self::end_zoom(shared, id, scale)
                    });
                }
            }
            (Command::StatusBar(config), native) if id == nsh_core::ROOT_ID => {
                if let Some(asked) = &self.asked {
                    asked.set_status_bar(config, native.view());
                }
                self.left.status_bar = false;
            }
            (Command::Dialog(dialog), native) if id == nsh_core::ROOT_ID => {
                crate::system::show_dialog(
                    &dialog,
                    self.alert_tint,
                    native.view(),
                    &self.control,
                    &self.dialogs,
                );
            }
            (Command::CloseDialog(dialog), _) if id == nsh_core::ROOT_ID => {
                crate::system::close_dialog(&self.dialogs, dialog);
            }
            (
                Command::PickImages {
                    id: request,
                    request: asked,
                },
                native,
            ) if id == nsh_core::ROOT_ID => {
                crate::picker::pick_images(request, asked, native.view(), &self.control);
            }
            (
                Command::FileRequest {
                    id: request_id,
                    request,
                },
                native,
            ) if id == nsh_core::ROOT_ID => match *request {
                nsh_core::file_dialog::FileRequest::OpenDialog(dialog) => {
                    crate::picker::pick_paths(request_id, dialog, native.view(), &self.control);
                }
                nsh_core::file_dialog::FileRequest::OpenPath(path) => {
                    let control = self.control.clone();
                    crate::preview::open(&path, native.view(), move |opened| {
                        let answer = match opened {
                            Ok(()) => nsh_core::EventPayload::file_answer(request_id, Vec::new()),
                            Err(error) => nsh_core::EventPayload::file_failed(request_id, error),
                        };
                        control.dispatch_event(
                            nsh_core::ROOT_ID,
                            nsh_core::EventKind::FileRequest,
                            answer,
                        );
                    });
                }
                _ => self.control.dispatch_event(
                    nsh_core::ROOT_ID,
                    nsh_core::EventKind::FileRequest,
                    nsh_core::EventPayload::file_failed(request_id, "not supported on iOS"),
                ),
            },
            (Command::Desktop(command), _) if id == nsh_core::ROOT_ID => {
                if let nsh_core::desktop::DesktopCommand::SetMenu(items) = *command {
                    crate::main_menu::set(&self.shared, items, self.mtm);
                }
            }
            (Command::Notification(command), _) if id == nsh_core::ROOT_ID => {
                let scale = self.display_scale();
                let (images, icons) = (&mut self.images, &mut self.notification_icons);
                crate::notifications::command(&self.control, &command, |source, done| {
                    icons.load(images, source, scale, done);
                });
            }
            (Command::MediaSession(command), _) if id == nsh_core::ROOT_ID => {
                crate::media_session::command(&self.media_session, &self.control, &command);
            }
            (
                Command::PickFiles {
                    id: request,
                    request: asked,
                },
                native,
            ) if id == nsh_core::ROOT_ID => {
                crate::picker::pick_files(request, asked, native.view(), &self.control);
            }
            (
                Command::RenderCanvas {
                    id: request,
                    drawing,
                    width,
                    height,
                    scale,
                    format,
                },
                _,
            ) if id == nsh_core::ROOT_ID => {
                let display_scale = self.display_scale();
                self.offscreen.render(
                    crate::canvas::RenderRequest {
                        id: request,
                        drawing,
                        width,
                        height,
                        scale,
                        format,
                    },
                    &mut self.images,
                    display_scale,
                    &self.control,
                );
            }
            (Command::Audio(command), _) if id == nsh_core::ROOT_ID => {
                use nsh_core::image::loader::AssetBase as Base;
                let base = self.images.asset_base().map(|base| match base {
                    crate::image::AssetBase::Http(url) => Base::Http(url.clone()),
                    crate::image::AssetBase::Directory(dir) => Base::Directory(dir.clone()),
                });
                crate::audio::command(&self.audio, &self.control, &command, base.as_ref());
            }
            (Command::SetJsResponder { block }, _) => self.set_js_responder(id, block),
            (Command::SetSelection { start, end }, Native::Input(input)) => {
                input.select(start, end)
            }
            (Command::InsertText(text), Native::Input(input)) => input.insert_text(&text),
            (Command::SetSelectionAt(at), Native::Input(input)) => input.place_caret(at),
            (Command::OpenEditMenu { bounds, actions }, Native::Input(input)) => {
                let view = input.editor_view();
                let rect = CGRect::new(
                    CGPoint::new(bounds.origin.x.0.into(), bounds.origin.y.0.into()),
                    CGSize::new(bounds.size.width.0.into(), bounds.size.height.0.into()),
                );
                // The bounds are in the root view (the surface's, or the
                // modal's the input is in).
                let rect = match self.root_view_of(view) {
                    Some(root) => view.convertRect_fromView(rect, Some(&root)),
                    None => rect,
                };
                crate::input::open_edit_menu(view, rect, actions);
            }
            (Command::CloseEditMenu, Native::Input(input)) => {
                crate::input::close_edit_menu(input.editor_view())
            }
            (Command::ClearJsResponder, _) => self.clear_js_responder(),
            (Command::EndPresses, _) => self.end_presses(id),
            (Command::Announce(text), _) => crate::system::announce(&text),
            (Command::Haptic(haptic), _) => self.target.haptics().play(haptic, self.mtm),
            (Command::Orientations(bits), _) if id == nsh_core::ROOT_ID => {
                self.orientations = Some(bits);
            }
            (Command::SetAppUrl(url) | Command::PushAppUrl(url), _) if id == nsh_core::ROOT_ID => {
                if let Some(activity) = &mut self.handoff {
                    activity.publish(&url);
                }
            }
            (Command::PerfMonitor(true), _) => self.measure(),
            (Command::PerfMonitor(false), _) => self.stop_measuring(),
            (Command::Tokens(tokens), _) => self.alert_tint = crate::system::alert_tint(&tokens),
            (Command::TextLocale(locale), _) => self.target.set_text_locale(locale),
            (Command::ImageInfo { id, uri }, _) => self.images.info(id, &uri),
            (Command::SetClipboard(text), _) => crate::system::set_clipboard(&text),
            (Command::SetClipboardItem(item), _) => match &item.html {
                Some(html) => crate::system::set_clipboard_html(&item.text, html),
                None => crate::system::set_clipboard(&item.text),
            },
            (Command::OpenUrl { id, url }, _) => crate::system::open_url(id, &url, &self.control),
            (Command::OpenAppSettings { id }, _) => {
                crate::system::open_app_settings(id, &self.control)
            }
            (Command::ReadClipboard { id, has_only }, _) => {
                let (has, text, denied) = crate::system::read_clipboard(has_only);
                let mut fields = vec![
                    ("id", PayloadValue::Number(id as f64)),
                    ("has", PayloadValue::Bool(has)),
                ];
                if let Some(text) = text {
                    fields.push(("text", PayloadValue::Str(text)));
                }
                if denied {
                    fields.push(("denied", PayloadValue::Bool(true)));
                }
                self.control.dispatch_event(
                    nsh_core::ROOT_ID,
                    EventKind::Clipboard,
                    EventPayload::Map(fields),
                );
            }
            (Command::SetClipboardImage(uri), _) => crate::system::set_clipboard_image(&uri),
            (Command::ReadClipboardImage { id, has_only }, _) => self.control.dispatch_event(
                nsh_core::ROOT_ID,
                EventKind::Clipboard,
                crate::system::read_clipboard_image(id, has_only),
            ),
            (Command::ReadClipboardFiles { id }, _) => {
                let control = self.control.clone();
                crate::system::read_clipboard_files(id, move |answer| {
                    control.dispatch_event(nsh_core::ROOT_ID, EventKind::Clipboard, answer);
                });
            }
            (Command::AccessibilityFocus, native) => {
                crate::system::accessibility_focus(native.accessibility_view())
            }
            // A surface is one window: its root names it.
            (Command::Back, _) => crate::navigation::default_back(&self.shared),
            (command, _) => log::warn!("{command:?} does not apply to view {id}"),
        }
    }

    /// An input event, if the input listens to it.
    pub(crate) fn input_event(&self, id: NodeId, kind: EventKind, payload: EventPayload) {
        if self.slot(id).is_some_and(|s| s.events.contains(kind)) {
            self.control.dispatch_event(id, kind, payload);
        }
    }

    /// The user edited an input. Always reported: the engine keeps the text
    /// for layout and stale-value checks even without a JS listener.
    pub(crate) fn input_changed(&mut self, id: NodeId, text: String) {
        let Some(Slot {
            native: Native::Input(input),
            ..
        }) = self.slot_mut(id)
        else {
            return;
        };
        input.count += 1;
        input.known.clone_from(&text);
        input.update_placeholder();
        let count = input.count;
        self.control.dispatch_event(
            id,
            EventKind::ChangeText,
            EventPayload::Text { text, count },
        );
    }

    /// The user edited input `id` to `text`, with the marked text `marked`
    /// (`None`: no composition). A composition that starts or changes is
    /// reported before the `onChangeText` of the text holding it, and one
    /// that ends after the `onChangeText` of the text it committed, as
    /// browsers order them. A callback that finds the text the engine
    /// knows is no edit: UIKit makes them as marked text is unmarked (the
    /// text it commits was reported with it), and counting one would leave
    /// a value JS wrote for the composition's end stale.
    pub(crate) fn input_edited(&mut self, id: NodeId, text: String, marked: Option<String>) {
        let known = match self.slot(id) {
            Some(Slot {
                native: Native::Input(input),
                ..
            }) => input.known == text,
            _ => false,
        };
        if known {
            self.input_composition(id, text, marked);
        } else if marked.is_some() {
            if let Some(Slot {
                native: Native::Input(input),
                ..
            }) = self.slot_mut(id)
                && let Some(change) = input.compose(marked)
            {
                self.composition_changed(id, change);
            }
            self.input_changed(id, text);
        } else {
            self.input_changed(id, text.clone());
            self.input_composition(id, text, marked);
        }
    }

    /// A UIKit callback of input `id` saw `text` with the marked text
    /// `marked` (`None`: no composition). Ignored while `text` is an edit
    /// not reported yet: the callback reporting it follows, so a commit's
    /// `onChangeText` comes before the composition's end.
    pub(crate) fn input_composition(&mut self, id: NodeId, text: String, marked: Option<String>) {
        let Some(Slot {
            native: Native::Input(input),
            ..
        }) = self.slot_mut(id)
        else {
            return;
        };
        if text != input.known {
            return;
        }
        if let Some(change) = input.compose(marked) {
            self.composition_changed(id, change);
        }
    }

    /// `onCompositionChange` of input `id`, if it listens.
    fn composition_changed(&self, id: NodeId, (composing, text): (bool, String)) {
        self.input_event(
            id,
            EventKind::CompositionChange,
            EventPayload::Map(vec![
                ("composing", nsh_core::PayloadValue::Bool(composing)),
                ("text", nsh_core::PayloadValue::Str(text)),
            ]),
        );
    }

    pub(crate) fn input_focused(&mut self, id: NodeId, focused: bool) {
        // Leaving an input ends its composition.
        if !focused
            && let Some(Slot {
                native: Native::Input(input),
                ..
            }) = self.slot_mut(id)
            && let Some(change) = input.compose(None)
        {
            self.composition_changed(id, change);
        }
        self.report_state(id, nsh_core::tailwind::state::FOCUSED, focused);
        let Some(s) = self.slot(id) else { return };
        let event = if focused {
            EventKind::Focus
        } else {
            EventKind::Blur
        };
        if s.events.contains(event) {
            self.control.dispatch_event(id, event, EventPayload::None);
        }
        if focused {
            self.focused = Some(id);
            // Moving between fields with the keyboard up.
            if self.keyboard > 0.0 {
                self.avoid_keyboard(&KeyboardMotion::now(0.25));
                self.pan_for_keyboard(&KeyboardMotion::now(0.25));
            }
        } else if self.focused == Some(id) {
            self.focused = None;
        }
        if !focused
            && let Some(view) = self.slot(id).map(|s| s.native.view().retain())
            && let Some(window) = view.window()
            && let Some(root) = self.root_view_of(&view)
        {
            // Another view or input may take the focus in this turn: the
            // target checks the window again then, and restores the root
            // only where no responder is left.
            self.target.restore_root_focus(root, window);
        }
    }

    /// The keyboard focus entered or left custom view `id`: its `focus:`
    /// styles follow (`onFocus` / `onBlur` are dispatched by the target).
    pub(crate) fn view_focused(
        &mut self,
        id: NodeId,
        focused: bool,
        direction: nsh_core::FocusDirection,
    ) {
        // A component whose own views had the focus loses it to this view.
        if focused
            && let Some(held) = self.component_focus.take_if(|held| *held != id)
            && let Some(Slot {
                native: Native::Component(host),
                ..
            }) = self.slot_mut(held)
            && host.handed
        {
            host.focus_changed(false, direction);
            self.report_state(held, nsh_core::tailwind::state::FOCUSED, false);
            self.control
                .dispatch_event(held, EventKind::Blur, EventPayload::None);
        }
        self.report_state(id, nsh_core::tailwind::state::FOCUSED, focused);
        if let Some(Slot {
            native: Native::Component(host),
            ..
        }) = self.slot_mut(id)
        {
            host.focus_changed(focused, direction);
            let handed = host.handed;
            self.component_focus = handed.then_some(id);
        }
    }

    /// Whether `id` or a logical ancestor listens to raw key events or
    /// mounts a capture rule. Walks the core's ancestry, preferring a
    /// portaled node's `key_parent` over the native Insert parent, so a
    /// scroll view or any other managed node counts and an Overlay keeps
    /// its app parent. Stops at the modal's own window boundary as the
    /// core's bubbling does.
    pub(crate) fn listens_keys(&self, id: NodeId) -> bool {
        let mut current = Some(id);
        let mut seen = rustc_hash::FxHashSet::default();
        while let Some(id) = current {
            if !seen.insert(id) {
                break;
            }
            let Some(slot) = self.slot(id) else { break };
            if slot.events.contains(EventKind::KeyDown)
                || slot.events.contains(EventKind::KeyUp)
                || !slot.key_capture.is_none()
            {
                return true;
            }
            if matches!(&slot.native, Native::Modal(_)) {
                break;
            }
            current = slot.key_parent.or(slot.parent);
        }
        false
    }

    /// Whether the enabled `id` or a logical ancestor captures `stroke`
    /// (the keymap's canonical keystroke) with its mounted `capture_keys`.
    pub(crate) fn captures_stroke(
        &self,
        id: NodeId,
        stroke: Option<&nsh_core::keymap::Keystroke>,
    ) -> bool {
        let mut current = Some(id);
        let mut seen = rustc_hash::FxHashSet::default();
        while let Some(id) = current {
            if !seen.insert(id) {
                break;
            }
            let Some(slot) = self.slot(id) else { break };
            if !slot.disabled && slot.key_capture.captures_key(stroke) {
                return true;
            }
            if matches!(&slot.native, Native::Modal(_)) {
                break;
            }
            current = slot.key_parent.or(slot.parent);
        }
        false
    }

    /// The native view whose subtree Tab walks from `view`: the modal view
    /// it is in, else the surface's root, so Tab never enters the stops a
    /// presented modal covers. `None` when the view is in neither.
    ///
    /// A presented modal covers what is under it: from the surface root
    /// (the responder while no view has the focus) or a view the modal
    /// covers, Tab walks the topmost modal presented over it instead, so
    /// the first Tab after a dialog opens with nothing focused reaches the
    /// dialog's first stop rather than a control behind it.
    pub(crate) fn focus_scope(&self, view: &UIView) -> Option<Retained<UIView>> {
        let mut current: Option<Retained<UIView>> = Some(view.retain());
        while let Some(v) = current {
            let tag = v.tag();
            if tag > 0
                && let Some(slot) = self.slot(tag as NodeId)
                && matches!(&slot.native, Native::Modal(_) | Native::Root(_))
            {
                return Some(self.modal_over(&v).unwrap_or(v));
            }
            current = v.superview();
        }
        None
    }

    /// The view of the topmost modal presented over `scope` (the surface
    /// root or a modal's view), in its window; `None` when none is.
    fn modal_over(&self, scope: &UIView) -> Option<Retained<UIView>> {
        self.modal_in_front(scope, |_| true)
            .map(|(_, modal)| Retained::into_super(modal.view.clone()))
    }

    /// The topmost modal presented over `scope` (the surface root or a
    /// modal's view) that `counts`, in its window, with its node.
    fn modal_in_front(
        &self,
        scope: &UIView,
        counts: impl Fn(&ModalHost) -> bool,
    ) -> Option<(NodeId, &ModalHost)> {
        let window = scope.window()?;
        let mut next = crate::navigation::controller_of(scope)?.presentedViewController();
        let mut top = None;
        while let Some(controller) = next {
            if let Some((id, modal)) = self.views.iter().find_map(|(id, slot)| match &slot.native {
                Native::Modal(modal)
                    if modal.presented
                        && std::ptr::eq(
                            Retained::as_ptr(&modal.controller).cast::<u8>(),
                            Retained::as_ptr(&controller).cast::<u8>(),
                        ) =>
                {
                    Some((id as NodeId, &**modal))
                }
                _ => None,
            }) && modal
                .view
                .window()
                .is_some_and(|w| std::ptr::eq::<objc2_ui_kit::UIWindow>(&*w, &*window))
                && counts(modal)
            {
                top = Some((id, modal));
            }
            next = controller.presentedViewController();
        }
        top
    }

    /// What going back as without the app's listeners acts on
    /// (`Command::Back`, [`nsh_core::navigation::back_target`]): the
    /// innermost stack that takes it inside the modal in front, else that
    /// modal; without a modal the innermost stack that takes it. A modal
    /// that leaves what is behind it usable (a sheet at or below its
    /// `largestUndimmedDetent`) counts only while the focus is in it, as
    /// with Escape. While a stack shown there moves, the answer is to wait.
    pub(crate) fn default_back(&self) -> Option<crate::navigation::DefaultBack> {
        use crate::navigation::DefaultBack;
        let root = self.ui_view(nsh_core::ROOT_ID)?;
        let front = self.modal_in_front(&root, |modal| {
            modal.controller.blocks_behind()
                || crate::navigation::first_responder(&modal.view).is_some()
        });
        let within = front.map_or(root, |(_, modal)| Retained::into_super(modal.view.clone()));
        if let Some(nav) = self.moving_stack(&within) {
            return Some(DefaultBack::Wait(nav.clone()));
        }
        let target = nsh_core::navigation::back_target(front.map(|(id, _)| id), false, |_| {
            self.back_stack(&within)
        })?;
        match target {
            nsh_core::navigation::Back::Stack(id) => {
                let nav = match self.splits.get(&id) {
                    Some(split) => &split.compact.nav,
                    None => match &self.slot(id)?.native {
                        Native::Stack(stack) => &stack.nav,
                        _ => return None,
                    },
                };
                Some(DefaultBack::Stack(nav.clone()))
            }
            nsh_core::navigation::Back::Modal(_) => {
                Some(DefaultBack::Modal(front?.1.controller.clone()))
            }
            nsh_core::navigation::Back::App => None,
        }
    }

    /// The stacks, a split's compact one included.
    fn stacks(
        &self,
    ) -> impl Iterator<Item = (NodeId, &Retained<crate::navigation::NavController>)> {
        self.views
            .iter()
            .filter_map(|(id, slot)| match &slot.native {
                Native::Stack(stack) => Some((id as NodeId, &stack.nav)),
                _ => None,
            })
            .chain(
                self.splits
                    .iter()
                    .map(|(&id, split)| (id, &split.compact.nav)),
            )
    }

    /// A stack shown inside `within` while a transition runs (its push, pop
    /// or swipe, or the presentation of the modal it is in): until it shows
    /// its new top page (`didShow`), it names the page that leaves as its
    /// top while its controllers are already without it.
    fn moving_stack(&self, within: &UIView) -> Option<&Retained<crate::navigation::NavController>> {
        self.stacks()
            .find(|(_, nav)| {
                nav.transitionCoordinator().is_some()
                    && nav
                        .viewIfLoaded()
                        .is_some_and(|view| shown_within(&view, within))
            })
            .map(|(_, nav)| nav)
    }

    /// The innermost stack (a split's compact one included) shown inside
    /// `within` that takes going back: it has a page to pop, or its only
    /// one hears it first (`popOnBack` false).
    fn back_stack(&self, within: &UIView) -> Option<NodeId> {
        let candidates: Vec<(NodeId, Retained<UIView>)> = self
            .stacks()
            .filter_map(|(id, nav)| {
                let view = nav.viewIfLoaded()?;
                let takes = nav.viewControllers().count() > 1
                    || self
                        .stack_back_press(id)
                        .is_some_and(|(_, _, prevent)| prevent);
                (takes && shown_within(&view, within)).then_some((id, view))
            })
            .collect();
        nsh_core::navigation::innermost(&candidates, |c, o| o.1.isDescendantOfView(&c.1))
            .map(|c| c.0)
    }

    /// Return pressed in an input that submits (`submitBehavior`): reports
    /// `onSubmitEditing`, then ends editing for `blurAndSubmit`.
    pub(crate) fn input_submitted(&mut self, id: NodeId, text: String) {
        let Some(Slot {
            native: Native::Input(input),
            events,
            ..
        }) = self.slot(id)
        else {
            return;
        };
        if events.contains(EventKind::SubmitEditing) {
            let count = input.count;
            self.control.dispatch_event(
                id,
                EventKind::SubmitEditing,
                EventPayload::Text { text, count },
            );
        }
        if input.submit() == SubmitBehavior::BlurAndSubmit {
            input.editor_view().resignFirstResponder();
        }
    }

    /// The software keyboard now covers `height` points of the surface,
    /// getting there as `motion` says.
    pub(crate) fn keyboard_changed(&mut self, height: f32, motion: KeyboardMotion) {
        self.keyboard = height;
        self.keyboard_motion = motion.clone();
        if height <= 0.0 {
            // Hiding: what moved up comes back down with the keyboard.
            self.avoid_keyboard(&motion);
            self.pan_for_keyboard(&motion);
            self.scroll_pages(&motion);
        } else {
            // Showing: the app may make room for the keyboard itself, in
            // the batch it answers with ([`Mounter::keyboard_settled`]). A
            // scroll view it lifts above the keyboard (a panel padded by
            // the keyboard's height) needs no inset: measured before that
            // batch, it would keep one as tall as the keyboard and scroll
            // its content up for nothing.
            self.keyboard_pending = true;
        }
    }

    /// The engine handled the keyboard's change: the batch the app
    /// answered with, if any, is applied. What the keyboard still covers
    /// of the focused input's scroll view gets a bottom inset; if the
    /// input is in no scroll view and still under the keyboard, its
    /// content moves up.
    pub(crate) fn keyboard_settled(&mut self) {
        if std::mem::take(&mut self.keyboard_pending) {
            let motion = self.keyboard_motion.clone();
            self.avoid_keyboard(&motion);
            self.pan_for_keyboard(&motion);
            self.scroll_pages(&motion);
        }
    }

    /// The pages of web views that the keyboard covers, which do not scroll
    /// for the user, show their focused field.
    fn scroll_pages(&self, motion: &KeyboardMotion) {
        let top = (self.keyboard > 0.0).then(|| self.keyboard_top()).flatten();
        self.web_keyboard.settled(top, |page, to| {
            let target = page.retain();
            let block = block2::RcBlock::new(move || target.setContentOffset(to));
            motion.aligned(page, || {
                UIView::animateWithDuration_delay_options_animations_completion(
                    motion.duration,
                    0.0,
                    motion.options(),
                    &block,
                    None,
                    self.mtm,
                )
            });
        });
    }

    /// Where the keyboard's top is, in window coordinates.
    fn keyboard_top(&self) -> Option<CGFloat> {
        let root = self.slot(nsh_core::ROOT_ID)?.native.view();
        // The bottom of the root's bounds: its origin moves when the root
        // itself is panned.
        let bounds = root.bounds();
        let bottom = root.convertPoint_toView(
            CGPoint::new(0.0, bounds.origin.y + bounds.size.height),
            None,
        );
        Some(bottom.y - self.keyboard as CGFloat)
    }

    /// The view that moves to keep input `id` clear of the keyboard when
    /// no scroll view holds it: its screen's or modal's content, else the
    /// surface's root (as Android's `adjustPan` moves the window).
    fn pan_container(&self, id: NodeId) -> Option<NodeId> {
        let mut view = self.slot(id)?.native.view().superview();
        while let Some(v) = view {
            if let Some(
                slot @ Slot {
                    native: Native::Screen(_) | Native::Modal(_) | Native::Root(_),
                    ..
                },
            ) = self.slot(v.tag() as NodeId)
                && std::ptr::eq::<UIView>(slot.native.view(), &*v)
            {
                return Some(v.tag() as NodeId);
            }
            view = v.superview();
        }
        Some(nsh_core::ROOT_ID)
    }

    /// The view that clips input `id` when the input is an editor's sink:
    /// the viewport the editor scrolls its caret in. Nothing of the editor
    /// shows below it, while the sink, held at the viewport's last point
    /// once its caret is scrolled out, reaches past it.
    fn sink_viewport(&self, id: NodeId) -> Option<&UIView> {
        let Native::Input(input) = &self.slot(id)?.native else {
            return None;
        };
        if !input.is_sink() {
            return None;
        }
        let mut view = input.view().superview();
        while let Some(v) = view {
            // A decorated parent holds its children in a view of its own.
            if let Some(slot) = self.slot(v.tag() as NodeId)
                && std::ptr::eq::<UIView>(slot.native.view(), &*v)
            {
                return slot.style.overflow_hidden.then(|| slot.native.view());
            }
            view = v.superview();
        }
        None
    }

    /// Keeps the focused input clear of the keyboard when no scroll view
    /// holds it: moves the content of its screen (or modal, or the
    /// surface) up by what the keyboard still covers of it after the app
    /// laid out, with a margin, along `motion`; moves it back when the
    /// keyboard hides, the input loses focus, or the app made room itself.
    /// An editor's sink counts only as far as its viewport's end
    /// ([`Self::sink_viewport`]): an editor above the keyboard stays where
    /// it is, wherever its caret is scrolled to.
    fn pan_for_keyboard(&mut self, motion: &KeyboardMotion) {
        let target = self.focused.filter(|_| self.keyboard > 0.0).and_then(|id| {
            let Some(Slot {
                native: Native::Input(input),
                ..
            }) = self.slot(id)
            else {
                return None;
            };
            if self.scroll_around(id).is_some() {
                return None;
            }
            let container = self.pan_container(id)?;
            let view = self.slot(container)?.native.view();
            let rect = laid_out_in_window(input.editor_view());
            // Where it would be unmoved.
            let end = |r: CGRect| r.origin.y + r.size.height + view.bounds().origin.y;
            let mut bottom = end(rect);
            let top = self.keyboard_top()?;
            if let Some(viewport) = self.sink_viewport(id) {
                let viewport = end(laid_out_in_window(viewport));
                // The app made room, to within a rounded point.
                if viewport <= top + 0.5 {
                    return Some((container, 0.0));
                }
                bottom = bottom.min(viewport);
            }
            let margin = 12.0;
            let covered = (bottom + margin - top).clamp(0.0, self.keyboard as CGFloat);
            Some((container, covered))
        });
        if let Some((previous, _)) = self.panned
            && target.is_none_or(|(id, _)| id != previous)
        {
            self.panned = None;
            if let Some(slot) = self.slot(previous) {
                set_pan(slot.native.view(), 0.0, motion, self.mtm);
            }
        }
        let Some((container, shift)) = target else {
            return;
        };
        let Some(slot) = self.slot(container) else {
            return;
        };
        let view = slot.native.view();
        if (view.bounds().origin.y - shift).abs() > 0.5 {
            set_pan(view, shift, motion, self.mtm);
        }
        self.panned = (shift > 0.0).then_some((container, shift));
    }

    /// Keeps the focused input visible: gives its scroll view a bottom inset
    /// as high as the part the keyboard covers, and scrolls to the input,
    /// both moving as the keyboard does.
    fn avoid_keyboard(&mut self, motion: &KeyboardMotion) {
        let scroll = self.focused.and_then(|id| self.scroll_around(id));
        if let Some(previous) = self.avoiding.take()
            && (Some(previous) != scroll.as_ref().map(|(id, _)| *id) || self.keyboard <= 0.0)
            && let Some(Slot {
                native: Native::Scroll(view),
                ..
            }) = self.slot(previous)
        {
            let (base, bar) = (
                self.base_inset(previous).bottom,
                self.base_bar_inset(previous).bottom,
            );
            set_bottom_inset(view, base, bar, None, motion, self.mtm);
        }
        let Some((scroll_id, scroll)) = scroll else {
            return;
        };
        if self.keyboard <= 0.0 {
            return;
        }
        if scroll.superview().is_none() {
            return;
        }
        // In window coordinates: the scroll view may be in a modal, which
        // is not inside the surface's root view.
        let frame = laid_out_in_window(&scroll);
        let Some(keyboard_top) = self.keyboard_top() else {
            return;
        };
        let covered = (frame.origin.y + frame.size.height - keyboard_top).max(0.0);
        let base = self.base_inset(scroll_id).bottom;
        let bar = self.base_bar_inset(scroll_id).bottom;
        let reveal = match self.focused.and_then(|id| self.slot(id)) {
            Some(Slot {
                native: Native::Input(input),
                ..
            }) => {
                let editor = input.editor_view();
                let rect = editor.convertRect_toView(editor.bounds(), Some(&scroll));
                let rect = with_keyboard_margin(rect);
                let insets = scroll.adjustedContentInset();
                let kept = insets.top + insets.bottom - scroll.contentInset().bottom;
                let room = frame.size.height - kept - base - covered;
                // One taller than what the keyboard leaves shows its caret.
                let caret = (rect.size.height > room && !crate::input::selects_text(editor))
                    .then(|| shown_caret(input, crate::input::caret_in_text(editor)?))
                    .flatten()
                    .map(|caret| input.view().convertRect_toView(caret, Some(&scroll)));
                Some(caret.map_or(rect, with_keyboard_margin))
            }
            _ => None,
        };
        set_bottom_inset(
            &scroll,
            base + covered,
            bar + covered,
            reveal,
            motion,
            self.mtm,
        );
        self.avoiding = Some(scroll_id);
    }

    /// The nearest app scroll view containing view `id`.
    /// The `contentInset` the app set on scroll view `id`.
    fn base_inset(&self, id: NodeId) -> objc2_ui_kit::UIEdgeInsets {
        ui_insets(
            self.slot(id)
                .and_then(|s| s.behavior.as_ref())
                .map(|b| b.content_inset)
                .unwrap_or_default(),
        )
    }

    /// The `scrollbarInset` the app set on scroll view `id`.
    fn base_bar_inset(&self, id: NodeId) -> objc2_ui_kit::UIEdgeInsets {
        ui_insets(
            self.slot(id)
                .and_then(|s| s.behavior.as_ref())
                .map(|b| b.scrollbar_inset)
                .unwrap_or_default(),
        )
    }

    /// The nearest scroll view around `view` (or `view` itself).
    fn scroll_of(&self, view: &UIView) -> Option<(&Slot, &UIScrollView)> {
        let mut view = Some(view.retain());
        while let Some(v) = view {
            if let Some(
                s @ Slot {
                    native: Native::Scroll(scroll),
                    ..
                },
            ) = self.slot(v.tag() as NodeId)
                && std::ptr::eq::<UIView>(scroll.as_ref(), &*v)
            {
                return Some((s, scroll));
            }
            view = v.superview();
        }
        None
    }

    /// How a touch on `view` treats the focused input's editing, when the
    /// touch is outside that input: its scroll view's
    /// `keyboardShouldPersistTaps`.
    pub(crate) fn keyboard_tap(&self, view: &UIView) -> Option<nsh_core::KeyboardTaps> {
        let Some(Slot {
            native: Native::Input(input),
            ..
        }) = self.focused.and_then(|id| self.slot(id))
        else {
            return None;
        };
        if view.isDescendantOfView(input.view()) {
            return None;
        }
        let (scroll, _) = self.scroll_of(view)?;
        Some(
            scroll
                .behavior
                .as_ref()
                .map_or_else(Default::default, |b| b.keyboard_taps),
        )
    }

    /// Counts views listening to touches; the trackers run while any does.
    fn touch_listener_changed(&mut self, listening: bool) {
        if listening {
            self.touch_listeners += 1;
        } else {
            self.touch_listeners = self.touch_listeners.saturating_sub(1);
        }
        let on = self.touch_listeners > 0;
        // Ensure the root view and every modal still carry a tracker while
        // touches are listened to. Gating this on `touch_trackers.is_empty()`
        // left a modal opened after the first tracker set (the root's tracker
        // outlives every modal) without one, so a modal reopened later never
        // delivered its JS touch gestures. `add_touch_tracker` dedupes by
        // node, so re-ensuring here each time is idempotent.
        if on {
            self.add_touch_tracker(nsh_core::ROOT_ID);
            let modals: Vec<NodeId> = self.modal_attached.iter().map(|&(id, _)| id).collect();
            for modal in modals {
                self.add_touch_tracker(modal);
            }
        }
        for (_, tracker) in &self.touch_trackers {
            tracker.setEnabled(on);
        }
    }

    /// Tracks touches on the root view `root` (the surface or a modal).
    fn add_touch_tracker(&mut self, root: NodeId) {
        if self.touch_trackers.iter().any(|(id, _)| *id == root) {
            return;
        }
        let Some(view) = self.slot(root).map(|s| s.native.view().retain()) else {
            return;
        };
        let tracker = crate::touch::TouchTracker::new(self.mtm, &self.target);
        tracker.setEnabled(self.touch_listeners > 0);
        view.addGestureRecognizer(&tracker);
        self.touch_trackers.push((root, tracker));
    }

    /// A link has a menu: from now on the root view and every modal open
    /// those of the links in them.
    fn give_links_menus(&mut self) {
        self.links_have_menus = true;
        self.add_link_menus(nsh_core::ROOT_ID);
        let modals: Vec<NodeId> = self.modal_attached.iter().map(|&(id, _)| id).collect();
        for modal in modals {
            self.add_link_menus(modal);
        }
    }

    fn add_link_menus(&mut self, root: NodeId) {
        let Some(view) = self.slot(root).map(|s| s.native.view().retain()) else {
            return;
        };
        let control = self.control.clone();
        let menus = crate::system_context_menu::LinkMenus::attach(&view, control, self.mtm);
        self.link_menus.push((root, menus));
    }

    /// The node under a touch at `point` of `view` (the view UIKit hit,
    /// which skips views without interaction such as text) and the nodes
    /// around it listening to touches, innermost first.
    pub(crate) fn touch_target(
        &self,
        view: &UIView,
        point: CGPoint,
    ) -> Option<(NodeId, Retained<UIView>, Vec<NodeId>)> {
        let mut target = None;
        let mut path = Vec::new();
        // The innermost view there, as React Native targets it.
        let mut current = Some(innermost(view, point));
        while let Some(v) = current {
            let id = v.tag() as NodeId;
            let slot = self
                .slot(id)
                .filter(|s| std::ptr::eq::<UIView>(s.native.view(), &*v));
            current = match slot {
                Some(s) => {
                    if target.is_none() {
                        target = Some((id, v.retain()));
                        if let Native::Text(tv) = &s.native {
                            let local = v.convertPoint_fromView(point, Some(view));
                            if let Some(link) = tv.link_at(local)
                                && link.events.contains(EventKind::Touch)
                            {
                                path.push(link.node);
                            }
                        }
                    }
                    if s.events.contains(EventKind::Touch) {
                        path.push(id);
                    }
                    // Screens, header items and modals are not subviews of
                    // their parent node's view.
                    match self.hosts.get(&id).and_then(|&p| self.slot(p)) {
                        Some(host) => Some(host.native.view().retain()),
                        None => v.superview(),
                    }
                }
                None => v.superview(),
            };
        }
        let (id, view) = target?;
        (!path.is_empty()).then_some((id, view, path))
    }

    /// Marks `id` as a cell of a mirrored list (or not), flipping it back.
    fn set_in_mirrored(&mut self, id: NodeId, mirrored: bool) {
        if let Some(c) = self.views.get_mut(id as usize)
            && c.in_mirrored != mirrored
        {
            c.in_mirrored = mirrored;
            if apply_dynamic(c, &self.animator, true).1 {
                self.untransformed.push(id);
            }
        }
    }

    /// A native scroll view took the touches over.
    pub(crate) fn cancel_touches(&self) {
        for (_, tracker) in &self.touch_trackers {
            tracker.cancel_all();
        }
    }

    /// A JS responder took the touches on `id`: with `block`, the scroll
    /// views and the pans (`pan_values`, a sheet's swipe to close) around it
    /// stop and the stacks around it take no swipe back until it lets go, and the presses of the views around it
    /// end without a press (the finger is the responder's: a drag of a
    /// selection handle is no tap on the text).
    fn set_js_responder(&mut self, id: NodeId, block: bool) {
        self.clear_js_responder();
        if !block {
            return;
        }
        // Empty since the clear above; put back below.
        let mut blocked = std::mem::take(&mut self.blocked_gestures);
        let mut block = |gesture: &UIGestureRecognizer| {
            if gesture.isEnabled() {
                // Turning it off also cancels a gesture that began.
                gesture.setEnabled(false);
                blocked.push(gesture.retain());
            }
        };
        let mut current = self.slot(id).and_then(|s| s.native.view().superview());
        while let Some(v) = current {
            for recognizer in v.gestureRecognizers().iter().flat_map(|r| r.iter()) {
                end_press(&recognizer);
            }
            let slot = self.slot(v.tag() as NodeId);
            if let Some(scroll) = v.downcast_ref::<UIScrollView>() {
                block(&scroll.panGestureRecognizer());
                // Only one that zooms has a pinch.
                if slot.is_some_and(|s| s.behavior.as_ref().is_some_and(|b| b.zooms()))
                    && let Some(pinch) = scroll.pinchGestureRecognizer()
                {
                    block(&pinch);
                }
            }
            // The view's own gestures: a drag on a list's index inside a
            // sheet is no drag of the sheet, and a second finger on it no
            // pinch of what holds it.
            if let Some(s) = slot {
                for gesture in s.gestures.moving() {
                    if gesture.view().is_some_and(|on| std::ptr::eq(&*on, &*v)) {
                        block(gesture);
                    }
                }
            }
            // A stack's view: its controller is the next responder.
            if let Some(nav) = v
                .nextResponder()
                .and_then(|r| r.downcast::<UINavigationController>().ok())
            {
                for swipe in crate::navigation::back_swipes(&nav) {
                    block(&swipe);
                }
            }
            current = v.superview();
        }
        self.blocked_gestures = blocked;
    }

    /// A responder took the touches on `id` as they moved: the presses on
    /// it and inside it end without a press.
    fn end_presses(&self, id: NodeId) {
        let Some(s) = self.slot(id) else { return };
        let view = s.native.view();
        for (_, tracker) in &self.touch_trackers {
            for recognizer in tracker.recognizers() {
                if recognizer
                    .view()
                    .is_some_and(|on| on.isDescendantOfView(view))
                {
                    end_press(&recognizer);
                }
            }
        }
    }

    /// Turns `gesture` on or off as the app asks. One a responder blocks
    /// ([`Mounter::set_js_responder`]) stays off, and comes back when it lets
    /// go only if the app still wants it.
    fn enable_gesture(&mut self, gesture: &UIGestureRecognizer, on: bool) {
        let blocked = self
            .blocked_gestures
            .iter()
            .position(|g| std::ptr::eq(&**g, gesture));
        match blocked {
            Some(_) if on => {}
            Some(at) => {
                self.blocked_gestures.swap_remove(at);
            }
            None => gesture.setEnabled(on),
        }
    }

    fn clear_js_responder(&mut self) {
        for gesture in self.blocked_gestures.drain(..) {
            gesture.setEnabled(true);
        }
    }

    /// Restore hardware-key delivery after a window or root-wide blur,
    /// including when the root itself was the only first responder.
    fn restore_root_focus(&self) {
        // A presented modal owns its responder scope, even with no input
        // focused. Do not route its keys to the background surface.
        if self
            .views
            .iter()
            .any(|(_, slot)| matches!(&slot.native, Native::Modal(modal) if modal.presented))
        {
            return;
        }
        if let Some(root) = self.slot(nsh_core::ROOT_ID)
            && let Some(window) = root.native.view().window()
        {
            self.target
                .restore_root_focus(root.native.view().retain(), window);
        }
    }

    pub(crate) fn dismiss_keyboard(&self) {
        if let Some(root) = self.slot(nsh_core::ROOT_ID) {
            root.native.view().window().map(|w| w.endEditing(true));
        }
        self.restore_root_focus();
    }

    /// The input being edited.
    pub(crate) fn focused(&self) -> Option<NodeId> {
        self.focused
    }

    /// Ends the editing of `input`, if it is still the first responder:
    /// `focused` lags a focus moved while the mounter is borrowed
    /// (`focus_node`).
    pub(crate) fn end_editing(&self, input: NodeId) {
        if let Some(Slot {
            native: Native::Input(input),
            ..
        }) = self.slot(input)
            && input.editor_view().isFirstResponder()
        {
            self.dismiss_keyboard();
        }
    }

    /// Where a fling of scroll view `id` ends when it snaps: `target` is
    /// UIKit's proposal, `velocity` in points per millisecond.
    pub(crate) fn snap_target(
        &self,
        id: NodeId,
        velocity: CGPoint,
        target: CGPoint,
    ) -> Option<CGPoint> {
        let Some(Slot {
            native: Native::Scroll(scroll),
            behavior: Some(b),
            horizontal,
            ..
        }) = self.slot(id)
        else {
            return None;
        };
        if !b.snaps() {
            return None;
        }
        let offset = scroll.contentOffset();
        let bounds = scroll.bounds().size;
        let content = scroll.contentSize();
        let (at, projected, v, viewport, length) = if *horizontal {
            (offset.x, target.x, velocity.x, bounds.width, content.width)
        } else {
            (
                offset.y,
                target.y,
                velocity.y,
                bounds.height,
                content.height,
            )
        };
        let snapped = b
            .snap_target(
                Points(at as f32),
                Points(projected as f32),
                v as f32,
                Points(viewport as f32),
                Points(length as f32),
            )?
            .0 as CGFloat;
        Some(if *horizontal {
            CGPoint::new(snapped, target.y)
        } else {
            CGPoint::new(target.x, snapped)
        })
    }

    /// The pan of scroll view `id` changed state (`scrollPanned:`): hands
    /// its drag on at its edges to the horizontal scroll view around it
    /// ([`crate::scroll_handoff`]). Returns the offsets to set and the
    /// events to send.
    pub(crate) fn scroll_panned(
        &mut self,
        id: NodeId,
        pan: &UIPanGestureRecognizer,
    ) -> Option<HandoffStep> {
        let state = pan.state();
        if state == UIGestureRecognizerState::Began {
            self.drag_handoff = self.handoff_around(id).map(|(inner, outer_id, outer)| {
                DragHandoff::begin(pan, (id, &inner), (outer_id, &outer))
            });
            return None;
        }
        let outer_id = self.drag_handoff.as_ref().filter(|h| h.inner == id)?.outer;
        let (inner, outer) = (self.scroll_by_id(id)?, self.scroll_by_id(outer_id)?);
        if state == UIGestureRecognizerState::Changed {
            return self.drag_handoff.as_mut()?.moved(pan, &inner, &outer);
        }
        let cancelled = state != UIGestureRecognizerState::Ended;
        if cancelled
            && state != UIGestureRecognizerState::Cancelled
            && state != UIGestureRecognizerState::Failed
        {
            return None;
        }
        let mut handoff = self.drag_handoff.take()?;
        let default;
        let behavior = match self.slot(outer_id)?.behavior.as_deref() {
            Some(b) => b,
            None => {
                default = nsh_core::ScrollBehavior::default();
                &default
            }
        };
        let (step, glides) = handoff.released(pan, cancelled, (&inner, &outer), behavior)?;
        if glides {
            self.handoff_glide = Some(outer_id);
        }
        Some(step)
    }

    /// Where scroll view `id` stays when the finger lifts: at its edge
    /// while the scroll view around holds its drag.
    pub(crate) fn handoff_holds(&self, id: NodeId) -> Option<CGPoint> {
        self.drag_handoff
            .as_ref()
            .filter(|h| h.inner == id && h.holds_outer())?;
        let inner = self.scroll_by_id(id)?;
        Some(DragHandoff::held_at(&inner))
    }

    /// Whether scroll view `id` was gliding to the end of a handed-on drag
    /// (its momentum ends now).
    pub(crate) fn take_handoff_glide(&mut self, id: NodeId) -> bool {
        self.handoff_glide.take_if(|g| *g == id).is_some()
    }

    fn scroll_by_id(&self, id: NodeId) -> Option<Retained<UIScrollView>> {
        match &self.slot(id)?.native {
            Native::Scroll(scroll) => Some(scroll.clone()),
            _ => None,
        }
    }

    /// Scroll view `id` and the nearest scroll view around it that takes
    /// its drags on: both horizontal and neither zoomable (UIKit hands
    /// zoomable ones' drags over itself).
    fn handoff_around(
        &self,
        id: NodeId,
    ) -> Option<(Retained<UIScrollView>, NodeId, Retained<UIScrollView>)> {
        let pans = |s: &Slot| s.horizontal && !s.behavior.as_ref().is_some_and(|b| b.zooms());
        let s = self.slot(id).filter(|s| pans(s))?;
        let Native::Scroll(inner) = &s.native else {
            return None;
        };
        let mut view = inner.superview();
        while let Some(v) = view {
            let around = v.tag() as NodeId;
            if let Some(
                o @ Slot {
                    native: Native::Scroll(outer),
                    ..
                },
            ) = self.slot(around)
                && std::ptr::eq::<UIView>(outer.as_ref(), &*v)
                && pans(o)
                && outer.isScrollEnabled()
            {
                return Some((inner.clone(), around, outer.clone()));
            }
            view = v.superview();
        }
        None
    }

    fn scroll_around(&self, id: NodeId) -> Option<(NodeId, Retained<UIScrollView>)> {
        let mut view = self.slot(id)?.native.view().superview();
        while let Some(v) = view {
            if let Some(Slot {
                native: Native::Scroll(scroll),
                ..
            }) = self.slot(v.tag() as NodeId)
                && std::ptr::eq::<UIView>(scroll.as_ref(), &*v)
            {
                return Some((v.tag() as NodeId, scroll.clone()));
            }
            view = v.superview();
        }
        None
    }

    /// Reshapes a view's background, border, corners, clipping and shadow.
    /// Applies a view style; with a transition, changes animate.
    fn set_view_style(
        &mut self,
        id: NodeId,
        style: ViewStyle,
        previews: Option<&crate::system_context_menu::ActivePreviews>,
    ) {
        let mtm = self.mtm;
        let target = self.target.clone();
        if self
            .slot(id)
            .is_some_and(|s| s.style.hidden != style.hidden)
        {
            self.bottom_bar_dirty = true;
        }
        let Some(s) = self.slot_mut(id) else { return };
        let view = s.native.view().retain();
        let layer = view.layer();
        layer.setDoubleSided(!style.backface_hidden);
        let old_filters = s
            .style
            .effects
            .as_ref()
            .map(|e| e.filters.clone())
            .unwrap_or_default();
        let keyframes_changed = s.style.animation != style.animation;
        let blend_changed = s.style.blend_mode != style.blend_mode;
        let cursor_changed = s.style.cursor != style.cursor;
        // Transitions apply to changes of a view already on screen, not to
        // its first style: there is nothing to transition from (`nsh_core`'s
        // `transition::restyle` and Android's mounter skip it the same way).
        let transition = style
            .transition
            .filter(|t| t.run_ms() > 0.0 && s.styled && view.window().is_some());
        if let Some(nsh) = s.native.nsh() {
            nsh.set_clip_path(style.clip_path().cloned());
        }
        s.style = style;
        s.styled = true;
        view.setHidden(s.style.hidden);
        if let Native::Screen(screen) = &s.native {
            screen.set_background(s.style.background_color);
        }
        match transition {
            Some(t) => {
                // Sublayers animate implicitly in the transaction; the
                // view's layer gets explicit animations.
                let this: *mut Self = self;
                crate::interaction::transition(&view, &t, || {
                    // SAFETY: `self` is borrowed mutably for the whole call;
                    // the closure runs synchronously inside it.
                    let this = unsafe { &mut *this };
                    this.decorate_animated(id);
                    if let Some(s) = this.views.get_mut(id as usize)
                        && apply_dynamic(s, &this.animator, true).1
                    {
                        this.untransformed.push(id);
                    }
                });
                if let Some(previews) = previews
                    && let Some(settle) =
                        crate::system_context_menu::animation_settle_delay(t.delay, t.run_ms())
                {
                    previews.mark_view_settled_after(&view, settle);
                }
            }
            None => {
                self.decorate(id);
                if let Some(s) = self.views.get_mut(id as usize)
                    && apply_dynamic(s, &self.animator, true).1
                {
                    self.untransformed.push(id);
                }
            }
        }
        let Some(s) = self.slot_mut(id) else { return };
        if keyframes_changed {
            let height = view.bounds().size.height;
            crate::interaction::keyframes(&layer, s.style.animation.as_ref(), height);
            if let Some(previews) = previews
                && let Some(a) = s.style.animation.as_ref()
                && let Some(iterations) = a.iterations.filter(|&n| n > 0)
                && let Some(settle) = crate::system_context_menu::animation_settle_delay(
                    a.delay,
                    a.duration.max(0.0) * iterations as f32,
                )
            {
                previews.mark_view_settled_after(&view, settle);
            }
        }
        if blend_changed {
            crate::interaction::blend(&layer, s.style.blend_mode);
        }
        if cursor_changed {
            let wanted = s.style.cursor != nsh_core::Cursor::Auto;
            match (&s.gestures.pointer, wanted) {
                (None, true) => {
                    let delegate = ProtocolObject::from_ref(&*target);
                    let i = objc2_ui_kit::UIPointerInteraction::initWithDelegate(
                        objc2_ui_kit::UIPointerInteraction::alloc(mtm),
                        Some(delegate),
                    );
                    view.addInteraction(ProtocolObject::from_ref(&*i));
                    s.gestures.pointer = Some(i);
                }
                (Some(i), false) => {
                    view.removeInteraction(ProtocolObject::from_ref(&**i));
                    s.gestures.pointer = None;
                }
                (Some(i), true) => i.invalidate(),
                _ => {}
            }
        }
        // Filters of images apply to their pixels: decode again.
        let new_filters = s
            .style
            .effects
            .as_ref()
            .map(|e| e.filters.clone())
            .unwrap_or_default();
        if matches!(s.native, Native::Image(_)) && old_filters != new_filters && s.image.is_some() {
            s.image_shown = false;
            s.image_pixels = 0;
            s.image_can_sharpen = false;
            if let Some(key) = s.image_key.take() {
                // It may be the earlier buffer's load too.
                s.image_earlier.take_if(|e| e.0 == key);
                self.images.cancel(id, &key);
            }
            if !self.pending_images.contains(&id) {
                self.pending_images.push(id);
            }
        }
        // Its corners clip the shader, or a GPU view's frames.
        if self.shaders.has(id) {
            self.layout_shader(id);
        }
        self.layout_gpu(id);
    }

    /// Restyles with Core Animation's implicit animations on.
    fn decorate_animated(&mut self, id: NodeId) {
        let (mtm, animator) = (self.mtm, &self.animator);
        let Some(s) = self.views.get_mut(id as usize) else {
            return;
        };
        let background = dynamic_background(s, animator);
        let kind = s.native.kind();
        let bound = bound_style(s, animator);
        s.decor.apply_animated(
            s.native.view(),
            kind,
            bound.as_ref().unwrap_or(&s.style),
            background,
            mtm,
        );
        if bound.is_some() {
            apply_bound_decor(s, animator);
        }
        if let Native::Text(text) = &s.native {
            text.decorated();
        }
        s.applied.background = None;
        s.applied.border_color = None;
    }

    /// The core asked for the states of `id` it reads (`active:`, ...).
    fn track_states(&mut self, id: NodeId, states: u16) {
        let Some(s) = self.slot_mut(id) else { return };
        if s.tracked == states {
            return;
        }
        s.tracked = states;
        // The core forgets the states it no longer tracks, and no hover
        // recognizer tells the end of one: left set, the next enter would be
        // no change and the next press would report it.
        s.states &= nsh_core::input::reported_states(states);
        let events = s.events;
        self.set_events(id, events);
    }

    /// An interaction state of `id` changed: tells the core if it reads it
    /// (the focus always: `nsh_core::input::reported_states`).
    fn report_state(&mut self, id: NodeId, bit: u16, on: bool) {
        if let Some(states) = self.change_state(id, bit, on) {
            self.control.set_states(id, states);
        }
    }

    /// Notes an interaction state of `id`: the states to tell the core, if
    /// it changed one it reads.
    fn change_state(&mut self, id: NodeId, bit: u16, on: bool) -> Option<u16> {
        let s = self.slot_mut(id)?;
        let states = if on { s.states | bit } else { s.states & !bit };
        if states == s.states {
            return None;
        }
        s.states = states;
        let reported = nsh_core::input::reported_states(s.tracked);
        (reported & bit != 0).then_some(states & reported)
    }

    /// A pointer (an iPad's, a Mac's mouse) entered (`Began`), moved over
    /// (`Changed`) or left view `id`, at `in_window` (the window's
    /// coordinates): `onMouseEnter`, `onMouseMove`, `onMouseLeave`.
    pub(crate) fn hover(
        &mut self,
        id: NodeId,
        state: UIGestureRecognizerState,
        in_window: CGPoint,
        modifiers: isize,
    ) {
        let on = matches!(
            state,
            UIGestureRecognizerState::Began | UIGestureRecognizerState::Changed
        );
        self.report_state(id, nsh_core::tailwind::state::HOVERED, on);
        let Some(events) = self.slot(id).map(|s| s.events) else {
            return;
        };
        // The movement that brings the pointer in is a move too, as on the
        // desktops and in the DOM.
        let kinds: &[EventKind] = match state {
            UIGestureRecognizerState::Began => &[EventKind::MouseEnter, EventKind::MouseMove],
            UIGestureRecognizerState::Changed => &[EventKind::MouseMove],
            UIGestureRecognizerState::Ended | UIGestureRecognizerState::Cancelled => {
                &[EventKind::MouseLeave]
            }
            _ => return,
        };
        if !kinds.iter().any(|&k| events.contains(k)) {
            return;
        }
        let Some(view) = self.slot(id).map(|s| s.native.view().retain()) else {
            return;
        };
        let (position, page_position) = self.pointer_positions(&view, in_window);
        // A hover recognizer only reports a pointer with no button down.
        let event =
            nsh_core::MouseEvent::new(position, page_position, key_modifiers(modifiers), None);
        for &kind in kinds.iter().filter(|&&k| events.contains(k)) {
            self.control
                .dispatch_event(id, kind, EventPayload::Mouse(event));
        }
    }

    /// A secondary click on view `id`, at `in_window` (the window's
    /// coordinates).
    pub(crate) fn context_menu(&mut self, id: NodeId, in_window: CGPoint, modifiers: isize) {
        let Some(view) = self.slot(id).map(|s| s.native.view().retain()) else {
            return;
        };
        let (position, page_position) = self.pointer_positions(&view, in_window);
        let event = nsh_core::ContextMenuEvent::new(
            position,
            page_position,
            key_modifiers(modifiers),
            Some(nsh_core::PointerType::Mouse),
        );
        self.control
            .dispatch_event(id, EventKind::ContextMenu, EventPayload::ContextMenu(event));
    }

    /// A drag of files entered (`entered`) or left listener `id`
    /// ([`crate::file_drop`]): its URLs are not known before the drop.
    pub(crate) fn file_drag(&mut self, id: NodeId, entered: bool) {
        let kind = if entered {
            EventKind::FileDragEnter
        } else {
            EventKind::FileDragLeave
        };
        if self.slot(id).is_some_and(|s| s.events.contains(kind)) {
            let payload = if entered {
                EventPayload::FileDrop(Vec::new())
            } else {
                EventPayload::None
            };
            self.control.dispatch_event(id, kind, payload);
        }
    }

    /// A drag of files moved over listener `id`, at `in_window` (the window's
    /// coordinates): reports `onFileDragOver` while `drag` is still active on
    /// the view and its position changed since the last report.
    pub(crate) fn file_drag_over(
        &mut self,
        id: NodeId,
        drag: crate::native_view::FileDrop,
        in_window: CGPoint,
    ) {
        let Some(slot) = self
            .slot(id)
            .filter(|s| s.events.contains(EventKind::FileDragOver))
        else {
            return;
        };
        let Some(nsh) = slot.native.nsh() else { return };
        let (position, page_position) = self.pointer_positions(slot.native.view(), in_window);
        let event = nsh_core::MouseEvent::new(position, page_position, Default::default(), None);
        if nsh.file_drag_moved(&drag, event) {
            self.control
                .dispatch_event(id, EventKind::FileDragOver, EventPayload::Mouse(event));
        }
    }

    /// Files `uris` were dropped on listener `id` at `in_window` (the
    /// window's coordinates), then the drag is over: `onFileDrop`, then
    /// `onFileDragLeave`, as the desktop backends report them.
    pub(crate) fn files_dropped(
        &mut self,
        id: NodeId,
        pending: crate::native_view::FileDrop,
        in_window: CGPoint,
        uris: Vec<String>,
    ) {
        let Some(slot) = self.slot(id) else { return };
        let Some(current) = slot.native.nsh().and_then(NshView::current_file_drop) else {
            return;
        };
        if !pending.same_listener(&current) {
            return;
        }
        if !uris.is_empty() {
            let (_, page_position) = self.pointer_positions(slot.native.view(), in_window);
            self.control.dispatch_event(
                id,
                EventKind::FileDrop,
                EventPayload::FileDropAt {
                    uris,
                    page_position,
                    modifiers: Default::default(),
                },
            );
        }
        if pending.same_drag(&current) {
            self.file_drag(id, false);
        }
    }

    /// Text (`text`, and `html` when the drag had some) was dropped on view
    /// `id` at `in_window` (the window's coordinates).
    pub(crate) fn text_dropped(
        &mut self,
        id: NodeId,
        in_window: CGPoint,
        text: String,
        html: String,
    ) {
        let Some(slot) = self.slot(id) else { return };
        if (text.is_empty() && html.is_empty()) || !slot.events.contains(EventKind::TextDrop) {
            return;
        }
        let view = slot.native.view().retain();
        let (_, page_position) = self.pointer_positions(&view, in_window);
        self.control.dispatch_event(
            id,
            EventKind::TextDrop,
            EventPayload::TextDrop(Box::new(nsh_core::TextDrop::new(text, html, page_position))),
        );
    }

    /// `in_window` (the window's coordinates) in `view` and in the root
    /// view it is in.
    fn pointer_positions(
        &self,
        view: &UIView,
        in_window: CGPoint,
    ) -> (nsh_core::Point<Points>, nsh_core::Point<Points>) {
        let window = crate::touch::window_of(view);
        let local = view.convertPoint_fromView(in_window, window.as_deref());
        let page = self.root_view_of(view).map_or(in_window, |root| {
            root.convertPoint_fromView(in_window, window.as_deref())
        });
        (
            point(Points(local.x as f32), Points(local.y as f32)),
            point(Points(page.x as f32), Points(page.y as f32)),
        )
    }

    /// The root view `view` is in: the surface's, or its modal's (touches'
    /// page coordinates are in it).
    pub(crate) fn root_view_of(&self, view: &UIView) -> Option<Retained<UIView>> {
        let mut current = Some(view.retain());
        while let Some(v) = current {
            let tag = v.tag() as NodeId;
            if tag == nsh_core::ROOT_ID
                || self
                    .slot(tag)
                    .is_some_and(|s| matches!(s.native, Native::Modal(_)))
            {
                return Some(v);
            }
            current = v.superview();
        }
        None
    }

    /// The pointer's look over view `id`.
    pub(crate) fn pointer_style(
        &self,
        id: NodeId,
    ) -> Option<Retained<objc2_ui_kit::UIPointerStyle>> {
        let s = self.slot(id)?;
        crate::interaction::pointer_style(s.native.view(), s.style.cursor, self.mtm)
    }

    fn decorate(&mut self, id: NodeId) {
        self.decorate_with(id, Decor::apply);
    }

    /// Like [`Mounter::decorate`] once a layout animation resized `id`: the
    /// decoration moves with the view ([`Decor::apply_along`]).
    fn decorate_along(&mut self, id: NodeId) {
        self.decorate_with(id, Decor::apply_along);
    }

    fn decorate_with(
        &mut self,
        id: NodeId,
        apply: fn(&mut Decor, &UIView, crate::decor::Kind, &ViewStyle, Color, MainThreadMarker),
    ) {
        let (mtm, animator) = (self.mtm, &self.animator);
        let Some(s) = self.views.get_mut(id as usize) else {
            return;
        };
        let background = dynamic_background(s, animator);
        let kind = s.native.kind();
        let bound = bound_style(s, animator);
        apply(
            &mut s.decor,
            s.native.view(),
            kind,
            bound.as_ref().unwrap_or(&s.style),
            background,
            mtm,
        );
        if bound.is_some() {
            apply_bound_decor(s, animator);
        }
        if let Native::Text(text) = &s.native {
            text.decorated();
        }
        s.applied.background = None;
        s.applied.border_color = None;
    }

    fn set_image(
        &mut self,
        id: NodeId,
        source: Option<ImageSource>,
        resize_mode: ResizeMode,
        options: nsh_core::ImageOptions,
    ) {
        let Some(s) = self.slot_mut(id) else { return };
        if !matches!(s.native, Native::Image(_)) {
            return;
        }
        // `center` shows the image at its own size and decodes it so,
        // `cover` and `fill` decode it to fill the view, the other modes to
        // fit it ([`crate::image::ImageLoader::request`]).
        let decode_size = |m: ResizeMode| match m {
            ResizeMode::Center => 0,
            m if crate::image::fills(m) => 1,
            _ => 2,
        };
        let same_decode = decode_size(s.decor.resize_mode()) == decode_size(resize_mode);
        s.decor
            .set_fit(resize_mode, options.position, options.rendering);
        let same_source = same_decode
            && s.image.as_ref().map(|src| &src.uri) == source.as_ref().map(|src| &src.uri);
        let same_look = s.image_options.placeholder == options.placeholder
            && s.image_options.blur_radius == options.blur_radius;
        s.image_options = options;
        if same_source && same_look {
            return;
        }
        let mut old = [s.image_key.take(), s.placeholder_key.take(), None];
        // From one pixel buffer to another, what shows stays until the new
        // one is ready, and so does the first load that would show something
        // newer.
        let pixels = s.image.as_ref().map(|i| &i.uri) != source.as_ref().map(|i| &i.uri)
            && crate::image::is_pixels(s.image.as_ref())
            && crate::image::is_pixels(source.as_ref());
        if !pixels {
            old[2] = s.image_earlier.take().map(|e| e.0);
        } else if !s.image_shown
            && s.image_earlier.is_none()
            && let (Some(mut image), Some(key)) = (s.image.take(), old[0].take())
        {
            // Only its size is read from here on: the app's pixels go now.
            image.data = None;
            s.image_earlier = Some(Box::new((key, image)));
        }
        if pixels && s.pictured != Pictured::Other {
            s.pictured = Pictured::Earlier;
        } else {
            s.pictured = Pictured::Other;
            s.decor.set_image(None, 0.0);
        }
        s.image_shown = false;
        s.image_pixels = 0;
        s.image_can_sharpen = false;
        s.image = source;
        let wants = s.image.is_some() || s.image_options.placeholder.is_some();
        // The same buffer set again shares its load.
        let earlier = s.image_earlier.as_ref().map(|e| e.0.clone());
        for key in old
            .into_iter()
            .flatten()
            .filter(|k| Some(k) != earlier.as_ref())
        {
            self.images.cancel(id, &key);
        }
        if wants {
            self.pending_images.push(id);
        }
    }

    /// The screen's pixels per point. Not `contentScaleFactor`: it stays 1
    /// on views that draw nothing themselves.
    fn display_scale(&self) -> CGFloat {
        let Some(root) = self.slot(nsh_core::ROOT_ID).map(|s| s.native.view()) else {
            return 2.0;
        };
        // SAFETY: a plain getter.
        let scale = unsafe { root.traitCollection().displayScale() };
        if scale > 0.0 {
            return scale;
        }
        root.window().map_or(2.0, |w| w.screen().scale())
    }

    /// The surface moved to a window (or out of one): the shaders in it
    /// take the pictures they missed, the GPU views render.
    pub(crate) fn window_changed(&mut self) {
        self.shaders.revisit();
        self.gpu.reveal();
        self.restore_root_focus();
        self.follow_background();
    }

    /// The surface's traits changed: on a screen of another scale (an
    /// external display, Catalyst), images decode again for it.
    pub(crate) fn traits_changed(&mut self) {
        let scale = self.display_scale();
        self.shaders.rescale(scale);
        self.gpu.rescale(scale);
        if scale == self.image_scale {
            return;
        }
        for (id, s) in self.views.iter_mut() {
            if !matches!(s.native, Native::Image(_))
                || (s.image.is_none() && s.image_options.placeholder.is_none())
            {
                continue;
            }
            let id = id as NodeId;
            for key in [s.image_key.take(), s.placeholder_key.take()]
                .into_iter()
                .flatten()
            {
                // It may be the earlier buffer's load too.
                s.image_earlier.take_if(|e| e.0 == key);
                self.images.cancel(id, &key);
            }
            if !self.pending_images.contains(&id) {
                self.pending_images.push(id);
            }
        }
        self.start_image_loads();
    }

    /// Queues a shown image for a sharper decode when it is now displayed
    /// larger than it was decoded for: its view laid out larger (a Markdown
    /// image whose box grows once its natural size is known, after a first
    /// decode at the size of its border alone), or an image zoomed in whose
    /// bytes are at hand ([`crate::image::zooms_in`]). A pinch never
    /// refetches a remote URI, and nothing replaces a larger image when the
    /// view shrinks.
    fn queue_sharper_image(&mut self, id: NodeId) -> bool {
        let Some(s) = self.slot(id) else { return false };
        if !s.image_shown || !s.image_can_sharpen || s.image_key.is_some() || s.image_pixels == 0 {
            return false;
        }
        let Native::Image(view) = &s.native else {
            return false;
        };
        let zoom = s
            .image
            .as_ref()
            .filter(|source| crate::image::zooms_in(source))
            .and_then(|_| crate::zoom::image_zoom(view))
            .unwrap_or(1.0);
        let bounds = view.bounds().size;
        let wanted =
            crate::image::display_pixels(bounds.width.max(bounds.height), self.image_scale, zoom);
        if wanted <= s.image_pixels || self.pending_images.contains(&id) {
            return false;
        }
        self.pending_images.push(id);
        true
    }

    /// A zoom of scroll view `id` ended at `scale` (a pinch, UIKit's zoom
    /// animation or a zoom command's, [`Self::end_zoom`]): the texts and
    /// canvases in it draw again at that resolution, and its images decode
    /// again at their zoomed size.
    pub(crate) fn zoom_ended(&mut self, id: NodeId, scale: CGFloat) {
        if let Some(zoom) = self.slot(id).and_then(Slot::zoom_view) {
            crate::zoom::sharpen(&zoom, scale);
            self.sharpen_zoomed_images(&zoom);
        }
    }

    /// Decodes the images in `zoom` again at their zoomed size. Of those read
    /// from the device or the app only the ones in sight: a page of photos
    /// holds the pixels of those looked at, not of all of them. The others
    /// follow as a pan brings them in ([`Self::scroll_ended`]).
    fn sharpen_zoomed_images(&mut self, zoom: &UIView) {
        for (id, seen) in crate::zoom::nodes_in(zoom) {
            let inline = |s: &Slot| s.image.as_ref().is_some_and(|i| i.data.is_some());
            if seen || self.slot(id).is_some_and(inline) {
                self.queue_sharper_image(id);
            }
        }
        self.start_image_loads();
    }

    /// Ends the zoom a zoom command set ([`crate::zoom::zoom_to`]), which
    /// UIKit does not report, on the main queue's next turn: one without
    /// animation ends while its batch is still being applied.
    fn end_zoom(shared: SharedMounter, id: NodeId, scale: CGFloat) {
        DispatchQueue::main().exec_async(move || {
            let mtm = MainThreadMarker::new().expect("main queue");
            if let Some(m) = shared.get(mtm).borrow_mut().as_mut() {
                m.zoom_ended(id, scale);
            }
        });
    }

    /// Starts loads queued during the batch, now that frames are known so
    /// images can be decoded at their display size.
    fn start_image_loads(&mut self) {
        let scale = self.display_scale();
        self.image_scale = scale;
        let pending = std::mem::take(&mut self.pending_images);
        let previews = (!pending.is_empty())
            .then(crate::system_context_menu::active_previews)
            .flatten();
        for id in pending {
            let Some(s) = self.slot(id) else { continue };
            let Native::Image(view) = &s.native else {
                continue;
            };
            let (max_pixels, cover) = image_pixels(s, view, scale);
            let first_load = !s.image_shown;
            let filters = s
                .style
                .effects
                .as_ref()
                .map(|e| &e.filters[..])
                .unwrap_or(&[]);
            let look = crate::image::Look {
                blur: s.image_options.blur_radius.0 + nsh_core::blur_radius(filters).0,
                matrix: nsh_core::compose_color_matrices(filters),
            };
            let source = s.image.as_ref().map(|s| (s.uri.clone(), s.data.clone()));
            if let Some((uri, data)) = source {
                if let Some(s) = self.slot_mut(id) {
                    s.image_pixels = max_pixels;
                }
                match self
                    .images
                    .request(id, &uri, data.as_ref(), max_pixels, cover, scale, look)
                {
                    Request::Ready(decoded) => {
                        if let Some(s) = self.slot_mut(id) {
                            let natural = decoded.natural_points(s.image.as_ref());
                            s.decor.set_image(Some((&decoded.image, natural)), 0.0);
                            s.image_shown = true;
                            s.pictured = Pictured::Source;
                            s.image_can_sharpen = decoded.can_sharpen;
                            if let Some(previews) = previews.as_ref() {
                                previews.mark_view_dirty(s.native.view());
                            }
                        }
                        if first_load {
                            self.image_event(id, Ok(&decoded));
                        }
                    }
                    Request::Pending => {
                        if let Some(s) = self.slot_mut(id) {
                            s.image_key = Some(ImageLoader::key(&uri, max_pixels, cover, look));
                            if first_load && s.events.contains(EventKind::LoadStart) {
                                self.control.dispatch_event(
                                    id,
                                    EventKind::LoadStart,
                                    EventPayload::None,
                                );
                            }
                        }
                    }
                }
            }
            self.start_placeholder(id, scale, previews.as_ref());
        }
        if let Some(previews) = previews.as_ref() {
            previews.flush();
        }
    }

    /// Requests image view `id`'s placeholder, until its image shows (or the
    /// pixel buffer before it does).
    fn start_placeholder(
        &mut self,
        id: NodeId,
        scale: CGFloat,
        previews: Option<&crate::system_context_menu::ActivePreviews>,
    ) {
        let Some(s) = self.slot(id) else { return };
        let Native::Image(view) = &s.native else {
            return;
        };
        if s.image_shown || s.pictured == Pictured::Earlier {
            return;
        }
        let Some(source) = s.image_options.placeholder.as_ref() else {
            return;
        };
        let (uri, data) = (source.uri.clone(), source.data.clone());
        let (max_pixels, cover) = image_pixels(s, view, scale);
        let plain = crate::image::Look::default();
        match self
            .images
            .request(id, &uri, data.as_ref(), max_pixels, cover, scale, plain)
        {
            Request::Ready(decoded) => {
                if let Some(s) = self.slot_mut(id) {
                    let natural = decoded.natural_points(s.image_options.placeholder.as_ref());
                    s.decor.set_image(Some((&decoded.image, natural)), 0.0);
                    s.pictured = Pictured::Other;
                    if let Some(previews) = previews {
                        previews.mark_view_dirty(s.native.view());
                    }
                }
            }
            Request::Pending => {
                if let Some(s) = self.slot_mut(id) {
                    s.placeholder_key = Some(ImageLoader::key(&uri, max_pixels, cover, plain));
                }
            }
        }
    }

    /// What canvas `id` draws; loads the images it draws.
    fn set_drawing(&mut self, id: NodeId, drawing: Arc<nsh_core::canvas::Drawing>) {
        let Some(Slot {
            native: Native::Canvas(view),
            ..
        }) = self.slot(id)
        else {
            return;
        };
        let view = view.clone();
        view.set_drawing(drawing.clone());
        // Not the view's `contentScaleFactor`: zooming raises it.
        let scale = self.display_scale();
        for image in drawing.images() {
            if view.has_image(&image.uri) {
                continue;
            }
            // At their natural size: the drawing may scale them anyway.
            match self.images.request(
                id,
                &image.uri,
                None,
                0,
                None,
                scale,
                crate::image::Look::default(),
            ) {
                Request::Ready(decoded) => view.set_image(image.uri.clone(), decoded.image),
                Request::Pending => {}
            }
        }
    }

    /// What the image loader reports.
    /// The scroll views the embedding app watches ([`crate::AppView::watch_scroll`]).
    pub(crate) fn watch_scrolls(&mut self, watchers: crate::ScrollWatchers) {
        self.scroll_watchers = watchers;
    }

    /// The images kept only to show them faster, for the surface to trim
    /// when it goes to the background or the system runs short of memory.
    pub(crate) fn image_caches(&self) -> crate::image::ImageCaches {
        self.images.caches()
    }

    pub(crate) fn load_event(&mut self, event: crate::image::LoadEvent) {
        use crate::image::LoadEvent;
        match event {
            LoadEvent::Decoded { id, key, result } => self.image_loaded(id, &key, result),
            LoadEvent::Bytes { id, uri, result } => self.images.bytes_ready(id, &uri, result),
            LoadEvent::Download { id, uri, headers } => {
                self.images.download(id, &uri, &headers);
            }
            LoadEvent::Progress {
                id: download_id,
                uri,
                loaded,
                total,
            } => {
                for id in self.images.waiting(download_id, &uri) {
                    let Some(s) = self.slot(id) else { continue };
                    if s.image.as_ref().is_some_and(|i| *i.uri == *uri)
                        && s.events.contains(EventKind::Progress)
                    {
                        self.control.dispatch_event(
                            id,
                            EventKind::Progress,
                            EventPayload::Map(vec![
                                ("loaded", PayloadValue::Number(loaded as f64)),
                                ("total", PayloadValue::Number(total as f64)),
                            ]),
                        );
                    }
                }
            }
            LoadEvent::Info { id, result } => {
                let mut fields = vec![("id", PayloadValue::Number(id as f64))];
                match result {
                    Ok((w, h)) => {
                        fields.push(("width", PayloadValue::Number(w as f64)));
                        fields.push(("height", PayloadValue::Number(h as f64)));
                    }
                    Err(message) => fields.push(("error", PayloadValue::Str(message))),
                }
                self.control.dispatch_event(
                    nsh_core::ROOT_ID,
                    EventKind::ImageInfo,
                    EventPayload::Map(fields),
                );
            }
        }
    }

    pub(crate) fn image_loaded(
        &mut self,
        request: u64,
        key: &str,
        result: Result<DecodedImage, String>,
    ) {
        let Some(ids) = self.images.finish(request, key, &result) else {
            return;
        };
        self.offscreen.image_loaded(key, &result, &self.control);
        self.notification_icons.image_loaded(key, &result);
        let previews = (!ids.is_empty())
            .then(crate::system_context_menu::active_previews)
            .flatten();
        for id in ids {
            if let Some(Slot {
                native: Native::Canvas(view),
                ..
            }) = self.slot(id)
            {
                // Canvas images are requested at their natural size.
                match (&result, key.strip_prefix("0@")) {
                    (Ok(decoded), Some(uri)) => {
                        view.set_image(uri.into(), decoded.image.clone());
                        if let Some(previews) = previews.as_ref() {
                            previews.mark_view_dirty(view);
                        }
                    }
                    (Err(message), _) => log::warn!("canvas image failed: {message}"),
                    _ => {}
                }
                continue;
            }
            let video_poster = match self.slot(id) {
                Some(s)
                    if s.poster_key.as_deref() == Some(key)
                        && matches!(&s.native, Native::Video(_)) =>
                {
                    match &s.native {
                        Native::Video(v) => Some(v.poster_mode()),
                        _ => None,
                    }
                }
                _ => None,
            };
            if let Some(mode) = video_poster {
                if let Some(s) = self.slot_mut(id) {
                    s.poster_key = None;
                    if let (Native::Video(v), Ok(decoded)) = (&mut s.native, &result) {
                        v.show_poster(decoded.image.clone(), mode);
                        if let Some(previews) = previews.as_ref() {
                            previews.mark_view_dirty(&v.view);
                        }
                    }
                }
                if let Err(message) = &result {
                    log::warn!("video poster failed: {message}");
                }
                continue;
            }
            if self.shaders.pictured()
                && let Some(s) = self.views.get(id as usize)
            {
                self.shaders.ui_changed(s.native.view());
            }
            let Some(s) = self.slot_mut(id) else { continue };
            // The source's too, when the app went back to that buffer.
            let current = s.image_key.as_deref() == Some(key);
            let earlier = s.image_earlier.as_ref().is_some_and(|e| e.0 == key);
            // A placeholder may be the image itself, which then shows as that.
            if s.placeholder_key.take_if(|k| k == key).is_some() && !current && !earlier {
                let shown = s.image_shown || s.pictured == Pictured::Earlier;
                if let (Ok(decoded), false) = (&result, shown) {
                    s.pictured = Pictured::Other;
                    let natural = decoded.natural_points(s.image_options.placeholder.as_ref());
                    s.decor.set_image(Some((&decoded.image, natural)), 0.0);
                    if let Some(previews) = previews.as_ref() {
                        previews.mark_view_dirty(s.native.view());
                    }
                }
                continue;
            }
            if let Some(earlier) = s.image_earlier.take_if(|e| !current && e.0 == key) {
                // It shows until the source's is ready.
                if let Ok(decoded) = &result {
                    let natural = decoded.natural_points(Some(&earlier.1));
                    s.decor.set_image(Some((&decoded.image, natural)), 0.0);
                    s.pictured = Pictured::Earlier;
                    if let Some(previews) = previews.as_ref() {
                        previews.mark_view_dirty(s.native.view());
                    }
                }
                continue;
            }
            if !current {
                continue;
            }
            s.image_key = None;
            let mut earlier = s.image_earlier.take();
            // A buffer replaces the one on screen at once, with no fade.
            let replaces = s.pictured == Pictured::Earlier;
            let first_load = !s.image_shown;
            match &result {
                Ok(decoded) => {
                    // A refinement keeps the displayed image until its sharper
                    // replacement is ready, without another JS load cycle.
                    // An active context menu preview is captured with
                    // `drawViewHierarchyInRect:afterScreenUpdates:YES` right
                    // after this decode; skipping the fade avoids snapshotting
                    // an invisible start frame.
                    let in_preview = previews
                        .as_ref()
                        .is_some_and(|previews| previews.mark_contained_dirty(s.native.view()));
                    let fade = if first_load && !in_preview && !replaces {
                        s.image_options.fade_ms.unwrap_or(0.0) as f64 / 1000.0
                    } else {
                        0.0
                    };
                    let natural = decoded.natural_points(s.image.as_ref());
                    s.decor.set_image(Some((&decoded.image, natural)), fade);
                    s.image_shown = true;
                    s.pictured = Pictured::Source;
                    s.image_can_sharpen = decoded.can_sharpen;
                    if first_load {
                        self.image_event(id, Ok(decoded));
                    }
                    if self.queue_sharper_image(id) {
                        self.start_image_loads();
                    }
                }
                Err(message) => {
                    log::warn!("image failed: {message}");
                    // The placeholder or already displayed image stays, the
                    // buffer before it does not.
                    if replaces {
                        s.pictured = Pictured::Other;
                        s.decor.set_image(None, 0.0);
                        // First: the placeholder may be that buffer.
                        if let Some(earlier) = earlier.take() {
                            self.images.cancel(id, &earlier.0);
                        }
                        let scale = self.image_scale;
                        self.start_placeholder(id, scale, previews.as_ref());
                    }
                    if first_load {
                        self.image_event(id, Err(message));
                    }
                }
            }
            if let Some(earlier) = earlier {
                self.images.cancel(id, &earlier.0);
            }
        }
        if let Some(previews) = previews.as_ref() {
            previews.flush();
        }
    }

    /// `onLoad` reports the source's size in pixels (as Android).
    fn image_event(&self, id: NodeId, result: Result<&DecodedImage, &String>) {
        let Some(s) = self.slot(id) else { return };
        match result {
            Ok(decoded) if s.events.contains(EventKind::Load) => {
                self.control.dispatch_event(
                    id,
                    EventKind::Load,
                    EventPayload::Image(size(
                        DevicePixels(decoded.width as i32),
                        DevicePixels(decoded.height as i32),
                    )),
                );
            }
            Err(message) if s.events.contains(EventKind::Error) => {
                self.control.dispatch_event(
                    id,
                    EventKind::Error,
                    EventPayload::Error {
                        message: message.clone(),
                    },
                );
            }
            _ => {}
        }
        if s.events.contains(EventKind::LoadEnd) {
            self.control
                .dispatch_event(id, EventKind::LoadEnd, EventPayload::None);
        }
    }

    fn set_events(&mut self, id: NodeId, events: EventMask) {
        let listened = self
            .slot(id)
            .is_some_and(|s| s.events.contains(EventKind::Touch));
        self.set_view_events(id, events);
        if let Some((_, area)) = self.areas.iter().find(|(a, _)| *a == id) {
            area.set_listens(events.contains(EventKind::SelectionChange));
        }
        let listens = self
            .slot(id)
            .is_some_and(|s| s.events.contains(EventKind::Touch));
        if listened != listens {
            self.touch_listener_changed(listens);
        }
        if events.contains(EventKind::Menu) && !self.links_have_menus {
            self.give_links_menus();
        }
    }

    fn set_view_events(&mut self, id: NodeId, events: EventMask) {
        let target = self.target.clone();
        let control = self.control.clone();
        let mtm = self.mtm;
        let Some(slot) = self.views.get_mut(id as usize) else {
            return;
        };
        let had_text_input = slot.events.contains(EventKind::TextInput);
        slot.events = events;
        if let Native::Web(web) = &slot.native {
            web.set_events(events);
        }
        if let Native::Modal(modal) = &slot.native {
            modal
                .controller
                .set_hears_back(events.contains(EventKind::BackPress));
        }
        if let Native::Input(input) = &mut slot.native {
            input.set_paste_listens(events.contains(EventKind::Paste));
            input.set_floating_listens(events.contains(EventKind::FloatingCursor));
        }
        let v = slot.values;
        let handoff = slot.pan_scroll_handoff;
        let activation = slot.pan_activation;
        let any = |kinds: &[EventKind]| kinds.iter().any(|&k| events.contains(k));
        let handles_press = any(&[
            EventKind::Press,
            EventKind::LongPress,
            EventKind::PressDown,
            EventKind::PressUp,
        ]);
        let own_press = handles_press || slot.tracked & nsh_core::tailwind::state::PRESSED != 0;
        let (links, links_long_press) = match &slot.native {
            Native::Text(t) => (t.has_links(), t.links_long_press()),
            _ => (false, false),
        };
        let wants_press = own_press || links;
        let wants_pan = v.pan_x.is_some()
            || v.pan_y.is_some()
            || any(&[EventKind::PanStart, EventKind::PanEnd]);
        let wants_pinch = v.pinch.is_some() || any(&[EventKind::PinchStart, EventKind::PinchEnd]);
        let wants_rotation =
            v.rotation.is_some() || any(&[EventKind::RotationStart, EventKind::RotationEnd]);
        let view = slot.native.view();
        let g = &mut slot.gestures;
        let delegate = ProtocolObject::from_ref(&*target);
        toggle(&mut g.press, wants_press, view, || {
            PressRecognizer::new(mtm, &target)
        });
        // SAFETY: every selector is implemented by `EventTarget`, which the
        // mounter keeps alive as long as the recognizers; so is the delegate.
        unsafe {
            toggle(&mut g.pan, wants_pan, view, || {
                new_pan(mtm, &target, activation, handoff)
            });
            toggle(&mut g.pinch, wants_pinch, view, || {
                let r = UIPinchGestureRecognizer::initWithTarget_action(
                    UIPinchGestureRecognizer::alloc(mtm),
                    Some(&target),
                    Some(sel!(handlePinch:)),
                );
                r.setDelegate(Some(delegate));
                r
            });
            toggle(&mut g.rotation, wants_rotation, view, || {
                let r = UIRotationGestureRecognizer::initWithTarget_action(
                    UIRotationGestureRecognizer::alloc(mtm),
                    Some(&target),
                    Some(sel!(handleRotation:)),
                );
                r.setDelegate(Some(delegate));
                r
            });
        }
        let gated = nsh_core::input::gate_activation(&v, events, activation);
        sync_gate(&mut g.gate, view, gated, mtm);
        if let Some(press) = &g.press {
            press.set_long_press(events.contains(EventKind::LongPress) || links_long_press);
            press.set_own(own_press, handles_press, nsh_core::input::has_tap(events));
            press.set_long_press_delay(slot.long_press_delay);
        }
        let wants_hover = nsh_core::input::hoverable(slot.tracked, events);
        toggle(&mut slot.gestures.hover, wants_hover, view, || {
            // SAFETY: `handleHover:` is implemented by the target, which
            // outlives the recognizer.
            unsafe {
                objc2_ui_kit::UIHoverGestureRecognizer::initWithTarget_action(
                    objc2_ui_kit::UIHoverGestureRecognizer::alloc(mtm),
                    Some(&target),
                    Some(sel!(handleHover:)),
                )
            }
        });
        let wants_context = events.contains(EventKind::ContextMenu);
        toggle(&mut slot.gestures.context, wants_context, view, || {
            // SAFETY: `handleContextMenu:` is implemented by the target,
            // which outlives the recognizer; `buttonMaskRequired` is
            // UIGestureRecognizer's (iOS 13.4), UIEventButtonMaskSecondary.
            unsafe {
                let r = objc2_ui_kit::UITapGestureRecognizer::initWithTarget_action(
                    objc2_ui_kit::UITapGestureRecognizer::alloc(mtm),
                    Some(&target),
                    Some(sel!(handleContextMenu:)),
                );
                let _: () = objc2::msg_send![&r, setButtonMaskRequired: 1isize << 1];
                // A finger has no buttons, so the mask does not hold it:
                // a tap would open the menu and cancel the presses inside.
                // Only a mouse or a trackpad (UITouchTypeIndirectPointer).
                let pointer = objc2_foundation::NSNumber::new_isize(3);
                r.setAllowedTouchTypes(&objc2_foundation::NSArray::from_retained_slice(&[pointer]));
                r
            }
        });
        let wants_drop =
            events.contains(EventKind::FileDrop) || events.contains(EventKind::TextDrop);
        match (&slot.gestures.file_drop, wants_drop) {
            (None, true) => {
                if let Some(i) = crate::file_drop::interaction(&target) {
                    // SAFETY: UIView's `addInteraction:` with a UIInteraction.
                    let _: () = unsafe { objc2::msg_send![view, addInteraction: &*i] };
                    slot.gestures.file_drop = Some(i);
                }
            }
            (Some(i), false) => {
                // SAFETY: UIView's `removeInteraction:` with its interaction.
                let _: () = unsafe { objc2::msg_send![view, removeInteraction: &**i] };
                slot.gestures.file_drop = None;
            }
            _ => {}
        }
        let wants_touch = events.contains(EventKind::Touch);
        if wants_drop
            || wants_press
            || wants_pan
            || wants_pinch
            || wants_rotation
            || wants_touch
            || wants_hover
            || wants_context
        {
            view.setUserInteractionEnabled(true);
        }
        if wants_touch || wants_pinch || wants_rotation {
            view.setMultipleTouchEnabled(true);
        }
        if let Some(nsh) = slot.native.nsh() {
            nsh.set_target(&target);
            nsh.set_events(events);
            nsh.set_pressable(events.contains(EventKind::Press), &control);
            nsh.update_focus_tap(&target);
            if had_text_input != events.contains(EventKind::TextInput) {
                nsh.sync_ime();
            }
        }
        self.sync_refresh(id);
    }

    /// Gives scroll view `id` the pull to refresh its events and behavior
    /// ask for: `UIRefreshControl`, or a pull detected here (Mac idiom, or
    /// the app's own indicator) with a spinner unless the app draws its
    /// own. Swapping keeps a refresh that runs.
    fn sync_refresh(&mut self, id: NodeId) {
        let target = self.target.clone();
        let (mtm, mac_idiom) = (self.mtm, self.mac_idiom);
        let Some(slot) = self.views.get_mut(id as usize) else {
            return;
        };
        let Native::Scroll(scroll) = &slot.native else {
            return;
        };
        let behavior = slot.behavior.as_deref().cloned().unwrap_or_default();
        // None: off; Some(None): UIRefreshControl; Some(Some(spinner)): custom.
        let wanted = slot.events.contains(EventKind::Refresh).then(|| {
            let own = behavior.refresh_indicator.is_some();
            (mac_idiom || own).then_some(!own)
        });
        let current = slot.gestures.refresh.as_ref().map(|r| match r {
            Refresh::Native(_) => None,
            Refresh::Custom { spinner, .. } => Some(spinner.is_some()),
        });
        if wanted == current {
            return;
        }
        let refreshing = match slot.gestures.refresh.take() {
            Some(Refresh::Native(control)) => {
                let refreshing = control.isRefreshing();
                scroll.setRefreshControl(None);
                refreshing
            }
            Some(Refresh::Custom {
                spinner,
                refreshing,
            }) => {
                if let Some(spinner) = spinner {
                    spinner.removeFromSuperview();
                }
                if refreshing {
                    let mut inset = scroll.contentInset();
                    inset.top = behavior.content_inset.top.0 as CGFloat;
                    target.with_discrete_scroll(|| scroll.setContentInset(inset));
                }
                refreshing
            }
            None => false,
        };
        match wanted {
            Some(Some(shows)) => {
                let spinner = shows.then(|| {
                    let spinner = UIActivityIndicatorView::initWithActivityIndicatorStyle(
                        UIActivityIndicatorView::alloc(mtm),
                        UIActivityIndicatorViewStyle::Medium,
                    );
                    spinner.setHidesWhenStopped(true);
                    place_spinner(
                        &spinner,
                        scroll.bounds().size.width as f32,
                        behavior.refresh_inset(),
                    );
                    scroll.addSubview(&spinner);
                    spinner
                });
                slot.gestures.refresh = Some(Refresh::Custom {
                    spinner,
                    refreshing: false,
                });
            }
            Some(None) => {
                let control = refresh_control(id, mtm);
                // SAFETY: `handleRefresh:` is implemented by the target.
                unsafe {
                    control.addTarget_action_forControlEvents(
                        Some(&target),
                        sel!(handleRefresh:),
                        UIControlEvents::ValueChanged,
                    )
                };
                scroll.setRefreshControl(Some(&control));
                slot.gestures.refresh = Some(Refresh::Native(control));
            }
            None => {}
        }
        if refreshing && wanted.is_some() {
            self.set_refreshing(id, true);
        }
    }

    /// Screens, header items and modals are not subviews of their parent:
    /// records them for [`Mounter::finish_navigation`]. Returns true if
    /// `child` is one of them.
    fn insert_hosted(&mut self, parent: NodeId, child: NodeId, before: Option<NodeId>) -> bool {
        let Some(c) = self.slot(child) else {
            return false;
        };
        match &c.native {
            Native::Screen(_) => {
                // Moved, or back before it was gone.
                if let Some(i) = (self.leaving.iter()).position(|l| l.id == child) {
                    let back = self.leaving.swap_remove(i);
                    self.drop_deleted(back.deleted);
                }
                if let Some(Slot {
                    native: Native::Stack(stack),
                    ..
                }) = self.slot_mut(parent)
                {
                    stack.screens.retain(|&s| s != child);
                    let pos = before
                        .and_then(|b| stack.screens.iter().position(|&s| s == b))
                        .unwrap_or(stack.screens.len());
                    stack.screens.insert(pos, child);
                    self.dirty_stacks.push(parent);
                }
            }
            Native::HeaderItem(_) => self.dirty_headers.push(parent),
            Native::Modal(_) => self.dirty_modals.push(child),
            // Inputs show it (`MountItem::Input`).
            Native::InputAccessory(_) => {}
            _ => return false,
        }
        self.hosts.insert(child, parent);
        true
    }

    /// The navigation controller that shows the pages of `stack`, and whose
    /// it is: a collapsed split shows its columns' pages in its compact
    /// stack, keyed by the split.
    fn shown_in(
        &self,
        stack: NodeId,
    ) -> Option<(NodeId, Retained<crate::navigation::NavController>)> {
        if let Some(split) = self.collapsed_split_of(stack) {
            let host = self.splits.get(&split)?;
            return Some((split, host.compact.nav.clone()));
        }
        match &self.slot(stack)?.native {
            Native::Stack(host) => Some((stack, host.nav.clone())),
            _ => None,
        }
    }

    /// The counterpart of [`Mounter::insert_hosted`] for removals.
    fn remove_hosted(&mut self, id: NodeId) -> bool {
        let Some(parent) = self.hosts.remove(&id) else {
            return false;
        };
        match self.slot(id).map(|s| &s.native) {
            Some(Native::Screen(screen)) => {
                let animation = screen.config.animation;
                let shader = self
                    .nav_shaders
                    .get(&id)
                    .filter(|_| !reduce_motion())
                    .cloned();
                let Some((key, nav)) = self.shown_in(parent) else {
                    return true;
                };
                let shown = nav
                    .topViewController()
                    .and_then(|c| c.downcast::<crate::navigation::ScreenController>().ok())
                    .is_some_and(|c| c.screen_id() == id);
                if let Some(Slot {
                    native: Native::Stack(stack),
                    ..
                }) = self.slot_mut(parent)
                {
                    stack.screens.retain(|&s| s != id);
                    stack.popped.retain(|&s| s != id);
                }
                let view = nav.view();
                self.dirty_stacks.push(parent);
                if !shown {
                    return true;
                }
                // The app may release it in this batch, its views first:
                // what the stack's change needs of it is kept, and what
                // showed is pictured now when it leaves through a shader.
                let through = shader.is_some();
                self.leaving_screens.insert(
                    key,
                    LeavingScreen {
                        id,
                        shader,
                        animation,
                    },
                );
                if through
                    && let Some(view) = view
                    && let Some(window) = view.window()
                {
                    let rect = view.convertRect_toView(view.bounds(), Some(&window));
                    let scale = self.display_scale();
                    self.shaders.hold(key, &window, rect, scale);
                }
            }
            Some(Native::HeaderItem(view)) => {
                view.removeFromSuperview();
                self.dirty_headers.push(parent);
            }
            Some(Native::Modal(modal)) => {
                let closes = modal.changes(false);
                self.dirty_modals.push(id);
                // Pictured with its content, which the app may release
                // before it closes.
                if closes
                    && !reduce_motion()
                    && self.nav_shaders.contains_key(&id)
                    && let Some(root) = self
                        .slot(nsh_core::ROOT_ID)
                        .map(|s| s.native.view().retain())
                    && let Some(window) = root.window()
                {
                    let rect = root.convertRect_toView(root.bounds(), Some(&window));
                    let scale = self.display_scale();
                    self.shaders.hold(nsh_core::ROOT_ID, &window, rect, scale);
                }
            }
            _ => {}
        }
        true
    }

    /// Starts dialog `id` coming (`shown`) or going through its
    /// `transitionShader`, over the window's part where the surface is;
    /// whether it does (the dialog then changes at once). Not where less
    /// motion is asked for, nor where the shader cannot draw: the dialog
    /// keeps its own motion.
    fn dialog_overlay(&mut self, id: NodeId, shown: bool) -> bool {
        if reduce_motion() {
            return false;
        }
        let Some(root) = self
            .slot(nsh_core::ROOT_ID)
            .map(|s| s.native.view().retain())
        else {
            return false;
        };
        let Some(window) = root.window() else {
            return false;
        };
        let rect = root.convertRect_toView(root.bounds(), Some(&window));
        let scale = self.display_scale();
        let Some(shader) = self.nav_shaders.get(&id) else {
            return false;
        };
        self.shaders
            .nav_overlay(nsh_core::ROOT_ID, &window, rect, scale, shader, !shown)
    }

    /// Applies the navigation changes of a batch once all its views exist
    /// and are laid out: pushes and pops screens, updates headers, presents
    /// and dismisses modals.
    fn finish_navigation(&mut self) {
        // Splits first: they adopt their columns' stacks and take their
        // pages into the compact stack, or give them back.
        let splits: Vec<NodeId> = self.splits.keys().copied().collect();
        for id in splits {
            self.sync_split(id);
        }
        let mut stacks = std::mem::take(&mut self.dirty_stacks);
        // A collapsed split's column shows in the split's compact stack.
        for id in &mut stacks {
            if let Some(split) = self.collapsed_split_of(*id) {
                *id = split;
            }
        }
        stacks.sort_unstable();
        stacks.dedup();
        for id in stacks {
            if self.splits.contains_key(&id) {
                self.reconcile_compact(id);
                continue;
            }
            let Some(Slot {
                native: Native::Stack(stack),
                ..
            }) = self.slot(id)
            else {
                continue;
            };
            if let Some(coordinator) = stack.nav.transitionCoordinator() {
                if !self.deferred_stacks.contains(&id) {
                    self.deferred_stacks.push(id);
                    // A modal presented or dismissed over the stack sets the
                    // coordinator too, and its end never reaches `didShow`.
                    let shared = self.shared.clone();
                    let done = RcBlock::new(
                        move |_: NonNull<
                            ProtocolObject<dyn UIViewControllerTransitionCoordinatorContext>,
                        >| { Self::finish_deferred(&shared, id) },
                    );
                    // Refused when the transition is already ending.
                    if !coordinator.animateAlongsideTransition_completion(None, Some(&done)) {
                        Self::finish_deferred(&self.shared, id);
                    }
                }
                continue;
            }
            let screens: Vec<_> = stack
                .screens
                .iter()
                .filter(|s| !stack.popped.contains(s))
                .filter_map(|&s| match self.slot(s).map(|s| &s.native) {
                    Some(Native::Screen(screen)) => {
                        Some((s, screen.controller.clone(), screen.config.animation))
                    }
                    _ => None,
                })
                .collect();
            let leaving = stack
                .nav
                .topViewController()
                .and_then(|c| c.downcast::<crate::navigation::ScreenController>().ok())
                .and_then(|c| match self.slot(c.screen_id()).map(|s| &s.native) {
                    Some(Native::Screen(screen)) => Some(screen.config.animation),
                    _ => None,
                });
            let top = screens.last().map(|s| s.0);
            let leaving_id = stack
                .nav
                .topViewController()
                .and_then(|c| c.downcast::<crate::navigation::ScreenController>().ok())
                .map(|c| c.screen_id());
            // The screen the app removed and released keeps its animation
            // and shader ([`Mounter::remove_hosted`]).
            let recorded = self
                .leaving_screens
                .remove(&id)
                .filter(|l| Some(l.id) == leaving_id);
            let leaving = leaving.or(recorded.as_ref().map(|l| l.animation));
            // Less motion asked for: UIKit's own (reduced) motion instead.
            let shaders = if reduce_motion() {
                (None, None)
            } else {
                (
                    top.and_then(|id| self.nav_shaders.get(&id)),
                    leaving_id
                        .and_then(|id| self.nav_shaders.get(&id))
                        .or(recorded.as_ref().and_then(|l| l.shader.as_ref())),
                )
            };
            let scale = self.display_scale();
            let motion = self.batch_motion;
            let Some(Slot {
                native: Native::Stack(stack),
                ..
            }) = self.views.get(id as usize).map(Box::as_ref)
            else {
                continue;
            };
            let overlays = &mut self.shaders;
            // Pictured before the change, which then happens at once.
            stack.reconcile(&screens, leaving, shaders, motion, |view, shader, pops| {
                let Some(window) = view.window() else {
                    return false;
                };
                let rect = view.convertRect_toView(view.bounds(), Some(&window));
                overlays.nav_overlay(id, &window, rect, scale, shader, pops)
            });
            // A page whose options arrive while it is already on screen: the
            // stack itself does not change, and the bar still has to follow.
            stack.sync_bottom_bar();
            if let Some(Slot {
                native: Native::Stack(stack),
                ..
            }) = self.slot_mut(id)
            {
                stack.contain();
            }
        }
        if std::mem::take(&mut self.bottom_bar_dirty) {
            for (_, slot) in self.views.iter() {
                if let Native::Stack(stack) = &slot.native {
                    stack.sync_bottom_bar();
                }
            }
            // A collapsed split's pages are in its compact stack.
            for split in self.splits.values() {
                split.compact.sync_bottom_bar();
            }
        }
        let mut headers = std::mem::take(&mut self.dirty_headers);
        headers.sort_unstable();
        headers.dedup();
        let mut follows = Vec::new();
        for id in headers {
            let Some(Slot {
                native: Native::Screen(screen),
                ..
            }) = self.slot(id)
            else {
                continue;
            };
            let press = Some(self.shared.clone());
            screen.apply_header(
                |item| match self.slot(item).map(|s| &s.native) {
                    Some(Native::HeaderItem(v)) => Some(Retained::into_super(v.clone())),
                    _ => None,
                },
                press,
                self.target.state_words(),
            );
            follows.push((
                id,
                screen.config.header_transparent && screen.config.header_background_on_scroll,
            ));
            if screen.config.large_title {
                // Large titles collapse as the content scrolls under them.
                if let Some(scroll) = first_scroll_view(&screen.view)
                    && scroll.contentInsetAdjustmentBehavior()
                        != UIScrollViewContentInsetAdjustmentBehavior::Automatic
                {
                    // UIKit keeps a scroll view at its top when its safe area
                    // changes, not when it starts to adjust for it. One
                    // already on screen (new content, or a header that turned
                    // large in place) would keep its offset: its content
                    // under the header, read as scrolled, the title collapsed.
                    let at_top =
                        scroll.contentOffset().y <= -scroll.adjustedContentInset().top + 0.5;
                    scroll.setContentInsetAdjustmentBehavior(
                        UIScrollViewContentInsetAdjustmentBehavior::Automatic,
                    );
                    if at_top {
                        let mut offset = scroll.contentOffset();
                        offset.y = -scroll.adjustedContentInset().top;
                        self.target
                            .with_discrete_scroll(|| scroll.setContentOffset(offset));
                    }
                }
            } else if let Some(scroll) = first_scroll_view(&screen.view)
                && scroll.contentInsetAdjustmentBehavior()
                    != UIScrollViewContentInsetAdjustmentBehavior::Never
            {
                let at_top = scroll.contentOffset().y <= -scroll.adjustedContentInset().top + 0.5;
                scroll.setContentInsetAdjustmentBehavior(
                    UIScrollViewContentInsetAdjustmentBehavior::Never,
                );
                if at_top {
                    let mut offset = scroll.contentOffset();
                    offset.y = -scroll.contentInset().top;
                    self.target
                        .with_discrete_scroll(|| scroll.setContentOffset(offset));
                }
            }
            screen.controller.follow_large_title();
            // A header changed under a transform is laid out for where the
            // stack is, not for the picture the transform shows.
            if let Some(nav) = screen.controller.navigationController() {
                crate::navigation::lay_out_header_in_place(&nav);
            }
        }
        for (id, follows) in follows {
            self.following_scroll.retain(|&other| other != id);
            if follows {
                self.following_scroll.push(id);
            }
        }
        self.finish_modals();
        let views = &self.views;
        self.following_scroll
            .retain(|&id| match views.get(id as usize).map(Box::as_ref) {
                Some(Slot {
                    native: Native::Screen(screen),
                    ..
                }) => {
                    screen.controller.follow_content_scroll();
                    true
                }
                _ => false,
            });
        // What no change used goes, but for stacks whose change waits for
        // UIKit's transition to end.
        let deferred = &self.deferred_stacks;
        self.leaving_screens
            .retain(|stack, _| deferred.contains(stack));
        self.shaders.release_held(|key| deferred.contains(&key));
        self.settle_pages();
    }

    /// Presents and dismisses the modals whose place in the tree changed.
    fn finish_modals(&mut self) {
        if std::mem::take(&mut self.tree_changed) {
            for i in 0..self.modal_attached.len() {
                let (id, was) = self.modal_attached[i];
                let now = self.in_tree(id);
                if now != was {
                    self.modal_attached[i].1 = now;
                    self.dirty_modals.push(id);
                }
            }
            crate::system::close_removed(&self.dialogs, |id| !self.in_tree(id));
        }
        // Taken along by a dismissal and hidden (or deleted) since: closed
        // once it ends.
        let control = self.control.clone();
        self.closing_taken.retain(|(id, controller)| {
            let gone = controller.presentingViewController().is_none();
            if gone {
                control.dispatch_event(*id, EventKind::Dismiss, EventPayload::None);
            }
            !gone
        });
        if self.dirty_modals.is_empty() {
            self.dismissed_now.clear();
            return;
        }
        let mut modals = std::mem::take(&mut self.dirty_modals);
        let mut seen = 0;
        while seen < modals.len() {
            let id = modals[seen];
            if modals[..seen].contains(&id) {
                modals.remove(seen);
            } else {
                seen += 1;
            }
        }
        let (shown, mut hidden): (Vec<NodeId>, Vec<NodeId>) =
            modals.into_iter().partition(|&id| self.in_tree(id));
        // Dismissals first, the lowest first: UIKit dismisses everything
        // above the modal it dismisses, so the ones the app hides over it
        // go with it, those it shows come back once it is gone, and one
        // presented now waits for it.
        hidden.sort_by_cached_key(|&id| self.modal(id).map_or(0, ModalHost::depth));
        // Taken along by a dismissal under it (its presentation was
        // UIKit's undoing, not the app's): reported closed when gone.
        for &id in &hidden {
            let Some(modal) = self.modal_mut(id) else {
                continue;
            };
            match modal.hidden_after_taken() {
                Some(true) => {
                    self.control
                        .dispatch_event(id, EventKind::Dismiss, EventPayload::None)
                }
                Some(false) => {
                    let controller = modal.controller.clone();
                    self.closing_taken.push((id, controller));
                }
                None => {}
            }
        }
        let mut handled = Vec::new();
        for &id in &hidden {
            if handled.contains(&id) {
                continue;
            }
            let Some(modal) = self.modal(id) else {
                continue;
            };
            let changes = modal.changes(false);
            let above = if changes {
                modal.modals_above()
            } else {
                Vec::new()
            };
            // Through its shader, pictured before it goes at once (where
            // the shader cannot draw, with its own motion).
            let at_once = changes && self.dialog_overlay(id, false);
            let mut gone = vec![id];
            for other in above {
                let hides = hidden.contains(&other);
                let Some(modal) = self.modal_mut(other) else {
                    continue;
                };
                if modal.dismissed_under() {
                    if hides {
                        gone.push(other);
                    } else {
                        self.waiting_modals.push(other);
                    }
                } else if hides {
                    // Closed by the user already (and reported).
                    modal.dismiss(false, || {});
                }
                if hides {
                    handled.push(other);
                }
            }
            let control = self.control.clone();
            let shared = self.shared.clone();
            if changes {
                self.dismissed_now.push(id);
            }
            let Some(modal) = self.modal_mut(id) else {
                continue;
            };
            modal.dismiss(at_once, move || {
                for &id in &gone {
                    control.dispatch_event(id, EventKind::Dismiss, EventPayload::None);
                }
                Self::present_waiting(&shared);
            });
        }
        let dismissed = std::mem::take(&mut self.dismissed_now);
        let Some(root) = self
            .slot(nsh_core::ROOT_ID)
            .map(|s| s.native.view().retain())
        else {
            return;
        };
        for id in shown {
            let Some(modal) = self.modal(id) else {
                continue;
            };
            if !modal.changes(true) {
                continue;
            }
            if let Some(awaited) = crate::navigation::transition_over(&root, &dismissed) {
                self.wait_for(id, &awaited);
                continue;
            }
            // Through its shader, pictured before it comes at once (where
            // the shader cannot draw, with its own motion).
            let at_once = self.dialog_overlay(id, true);
            if let Some(modal) = self.modal_mut(id) {
                modal.present(&root, at_once);
            }
        }
    }

    /// Whether `id` is in the tree: its parents lead to the root. A view
    /// whose parent was deleted keeps its id until its own deletion, and a
    /// new view may take that id: the walk stops after as many steps as
    /// there are views.
    fn in_tree(&self, mut id: NodeId) -> bool {
        for _ in 0..self.views.len() {
            if id == nsh_core::ROOT_ID {
                return true;
            }
            match self.slot(id).and_then(|s| s.parent) {
                Some(parent) => id = parent,
                None => return false,
            }
        }
        false
    }

    /// Whether the app still has the web view `id` that shows `web`: one it
    /// took out may show on as its removal animates.
    pub(crate) fn has_web(&self, id: NodeId, web: &UIView) -> bool {
        matches!(self.slot(id).map(|s| &s.native), Some(Native::Web(host)) if host.shows(web))
            && self.in_tree(id)
    }

    fn modal(&self, id: NodeId) -> Option<&ModalHost> {
        match self.slot(id) {
            Some(Slot {
                native: Native::Modal(modal),
                ..
            }) => Some(modal),
            _ => None,
        }
    }

    /// Takes the app's alerts and modals off the screen, at once: UIKit
    /// presents them, so they would stay over what comes after the app.
    pub(crate) fn close_modals(&mut self) {
        crate::system::close_dialogs(&self.dialogs);
        let mut modals: Vec<NodeId> = self.modal_attached.iter().map(|&(id, _)| id).collect();
        // The lowest first: it takes the ones above it along.
        modals.sort_by_cached_key(|&id| self.modal(id).map_or(0, ModalHost::depth));
        for id in modals {
            if let Some(modal) = self.modal_mut(id) {
                modal.dismiss(true, || {});
            }
        }
    }

    fn modal_mut(&mut self, id: NodeId) -> Option<&mut ModalHost> {
        match self.slot_mut(id) {
            Some(Slot {
                native: Native::Modal(modal),
                ..
            }) => Some(modal),
            _ => None,
        }
    }

    /// Modal `id` is presented once the transition of `awaited` ends
    /// ([`Mounter::present_waiting`]), and NSH's dismissal presents the
    /// waiting modals when it is done. One NSH just dismissed with no
    /// transition yet, or whose dismissal waited for a transition that
    /// ended, is looked at again on the main queue's next turn: by then its
    /// transition runs, or it is gone, or UIKit refused it.
    fn wait_for(&mut self, id: NodeId, awaited: &objc2_ui_kit::UIViewController) {
        if !self.waiting_modals.contains(&id) {
            self.waiting_modals.push(id);
        }
        // Presented once that modal is gone: its dismissal's end does so.
        if crate::navigation::held_under_system_ui(awaited) {
            return;
        }
        let Some(coordinator) = awaited.transitionCoordinator() else {
            return Self::present_waiting(&self.shared);
        };
        let shared = self.shared.clone();
        let done = RcBlock::new(
            move |_: NonNull<ProtocolObject<dyn UIViewControllerTransitionCoordinatorContext>>| {
                Self::present_waiting(&shared)
            },
        );
        // Refused when the transition is already ending.
        if !coordinator.animateAlongsideTransition_completion(None, Some(&done)) {
            Self::present_waiting(&self.shared);
        }
    }

    /// Presents the modals waiting for a transition to end
    /// ([`Mounter::wait_for`]), reports the taken ones hidden since
    /// (`closing_taken`) and drops the content of those gone, on the main
    /// queue's next turn: the controller that left is out of the
    /// presentation by then. One still in the way of another transition
    /// waits again.
    fn present_waiting(shared: &SharedMounter) {
        let shared = shared.clone();
        DispatchQueue::main().exec_async(move || {
            let mtm = MainThreadMarker::new().expect("main queue");
            let mut mounter = shared.get(mtm).borrow_mut();
            let Some(m) = mounter.as_mut() else { return };
            m.drop_gone_modals();
            if !(m.waiting_modals.is_empty() && m.closing_taken.is_empty()) {
                let waiting = std::mem::take(&mut m.waiting_modals);
                m.dirty_modals.extend(waiting);
                // The wait took ticks of those a page has to come in.
                m.shaders.revisit();
                m.finish_navigation();
            }
        });
    }

    /// A stack is about to show a screen: its header options apply.
    pub(crate) fn stack_will_show(
        &mut self,
        nav: &objc2_ui_kit::UINavigationController,
        controller: &objc2_ui_kit::UIViewController,
        animated: bool,
    ) {
        // A page shown again is back in the window: the shaders in it take
        // the pictures they missed, the GPU views render.
        self.shaders.revisit();
        self.gpu.reveal();
        let Some(screen) = controller.downcast_ref::<crate::navigation::ScreenController>() else {
            return;
        };
        let Some(Slot {
            native: Native::Screen(screen),
            ..
        }) = self.slot(screen.screen_id())
        else {
            return;
        };
        let c = &screen.config;
        if !(c.header_visible && animated && crate::navigation::show_bar_along_transition(nav)) {
            nav.setNavigationBarHidden_animated(!c.header_visible, animated);
        }
        crate::navigation::style_bar(&nav.navigationBar(), c);
    }

    /// A stack finished a transition: screens the user popped (back button,
    /// swipe) are reported so the app removes them.
    pub(crate) fn stack_did_show(&mut self, id: NodeId) {
        self.shaders.revisit();
        self.gpu.reveal();
        if self.splits.contains_key(&id) {
            self.compact_did_show(id);
        } else {
            self.report_popped(id);
        }
        if self.deferred_stacks.contains(&id) {
            Self::finish_deferred(&self.shared, id);
        }
    }

    /// Applies the orientations the root was last given, once no stack is
    /// pushing or popping and nothing is being presented: UIKit can cancel
    /// a push the screen starts turning during, which reads as the user
    /// going back.
    pub(crate) fn apply_orientations(&mut self) {
        let Some(bits) = self.orientations else {
            return;
        };
        if self.orientations_waiting {
            return;
        }
        let Some(root) = self.ui_view(nsh_core::ROOT_ID) else {
            return;
        };
        let presenting = root
            .window()
            .and_then(|w| w.rootViewController())
            .and_then(|c| c.transitionCoordinator());
        let moving = presenting.or_else(|| {
            self.views.iter().find_map(|(_, slot)| match &slot.native {
                Native::Stack(stack) => stack.nav.transitionCoordinator(),
                _ => None,
            })
        });
        if let Some(coordinator) = moving {
            self.orientations_waiting = true;
            let shared = self.shared.clone();
            let done = RcBlock::new(
                move |_: NonNull<
                    ProtocolObject<dyn UIViewControllerTransitionCoordinatorContext>,
                >| {
                    // On the next turn, as the stacks catch up
                    // (`finish_deferred`): the coordinator outlives this
                    // callback, and a push they make waits its turn too.
                    let shared = shared.clone();
                    DispatchQueue::main().exec_async(move || {
                        let mtm = MainThreadMarker::new().expect("main queue");
                        if let Some(m) = shared.get(mtm).borrow_mut().as_mut() {
                            m.orientations_waiting = false;
                            m.apply_orientations();
                        }
                    });
                },
            );
            // Refused when the transition is already ending.
            if coordinator.animateAlongsideTransition_completion(None, Some(&done)) {
                return;
            }
            self.orientations_waiting = false;
        }
        self.orientations = None;
        if let Some(asked) = &self.asked {
            asked.set_orientations(bits, &root);
        }
    }

    /// Applies the changes stack `id` deferred during a transition, on the
    /// next main-queue turn (the transition coordinator outlives the
    /// callbacks that end it), unless another callback already did.
    fn finish_deferred(shared: &SharedMounter, id: NodeId) {
        let shared = shared.clone();
        DispatchQueue::main().exec_async(move || {
            let mtm = MainThreadMarker::new().expect("main queue");
            if let Some(m) = shared.get(mtm).borrow_mut().as_mut()
                && let Some(i) = m.deferred_stacks.iter().position(|&s| s == id)
            {
                m.deferred_stacks.swap_remove(i);
                m.dirty_stacks.push(id);
                // As in `present_waiting`.
                m.shaders.revisit();
                m.finish_navigation();
            }
        });
    }

    /// Reports the screens of stack `id` that the user popped natively.
    fn report_popped(&mut self, id: NodeId) {
        let Some(Slot {
            native: Native::Stack(stack),
            ..
        }) = self.slot(id)
        else {
            return;
        };
        let shown = stack.nav.viewControllers();
        // Screens the controller had and lost; not those still waiting for
        // a transition to end.
        let gone: Vec<NodeId> = stack
            .applied
            .borrow()
            .iter()
            .copied()
            .filter(|s| stack.screens.contains(s))
            .filter(|s| !stack.popped.contains(s))
            .filter(|&s| match self.slot(s).map(|s| &s.native) {
                Some(Native::Screen(screen)) => !shown.iter().any(|c| {
                    std::ptr::eq::<objc2_ui_kit::UIViewController>(&*c, screen.controller.as_ref())
                }),
                _ => false,
            })
            .collect();
        if gone.is_empty() {
            return;
        }
        if let Some(Slot {
            native: Native::Stack(stack),
            ..
        }) = self.slot_mut(id)
        {
            stack.popped.extend(&gone);
        }
        let top = gone.last().copied();
        for screen in gone {
            self.dismiss_popped(screen, Some(screen) == top);
        }
    }

    /// Tells the app that the user popped `screen` (`shown`: the page the
    /// user saw leave; others went with it at once). First, on the same
    /// queue, the core, so that taking the page out moves none of its
    /// heroes back: for the page shown, when the pop ran their flight
    /// ([`Mounter::hero_flights`]), however many of them moved (without
    /// one, the core moves them back from it); for a page under it, when
    /// it has any, as it never showed in the pop.
    fn dismiss_popped(&self, screen: NodeId, shown: bool) {
        if let Some(Slot {
            native: Native::Screen(s),
            ..
        }) = self.slot(screen)
            && (s.heroes_flying.replace(false) || (!shown && !s.config.hero_links.is_empty()))
        {
            self.control.heroes_returned(screen);
        }
        self.control
            .dispatch_event(screen, EventKind::Dismiss, EventPayload::None);
    }

    /// The heroes of page `id` and their sources, for a pop UIKit makes of
    /// it ([`crate::hero`]); `None` when it has none
    /// ([`nsh_core::ScreenConfig::hero_links`], those it had when the pop
    /// started). The page's `Dismiss` then tells the core that they moved,
    /// unless [`Mounter::heroes_landed`] hears of the pop being cancelled.
    pub(crate) fn hero_flights(&self, id: NodeId) -> Option<Vec<crate::hero::Hero>> {
        let Some(Slot {
            native: Native::Screen(screen),
            ..
        }) = self.slot(id)
        else {
            return None;
        };
        if screen.config.hero_links.is_empty() {
            return None;
        }
        screen.heroes_flying.set(true);
        Some(
            screen
                .config
                .hero_links
                .iter()
                .filter_map(|&link| {
                    Some(crate::hero::Hero {
                        link,
                        hero: self.ui_view(link.hero)?,
                        source: self.ui_view(link.source)?,
                    })
                })
                .collect(),
        )
    }

    /// The pop that moved the heroes of page `id` ended (`cancelled`: the
    /// page stays, and its next `Dismiss` is not of that pop). Answers
    /// whether the app took the page out meanwhile.
    pub(crate) fn heroes_landed(&self, id: NodeId, cancelled: bool) -> bool {
        let Some(Slot {
            native: Native::Screen(screen),
            ..
        }) = self.slot(id)
        else {
            return true;
        };
        if cancelled {
            screen.heroes_flying.set(false);
        }
        !self.hosts.get(&id).is_some_and(|&stack| {
            matches!(
                self.slot(stack),
                Some(Slot { native: Native::Stack(stack), .. }) if stack.screens.contains(&id)
            )
        })
    }

    /// The top screen of stack `id`, whether it listens to `onBackPress`
    /// and whether it keeps the user (`popOnBack` false).
    pub(crate) fn stack_back_press(&self, id: NodeId) -> Option<(NodeId, bool, bool)> {
        let top = match self.splits.get(&id) {
            // The compact stack's top page, whichever column it is of.
            Some(split) => compact_top(split)?,
            None => {
                let Some(Slot {
                    native: Native::Stack(stack),
                    ..
                }) = self.slot(id)
                else {
                    return None;
                };
                *stack
                    .screens
                    .iter()
                    .rev()
                    .find(|s| !stack.popped.contains(s))?
            }
        };
        match self.slot(top) {
            Some(Slot {
                native: Native::Screen(screen),
                events,
                ..
            }) => Some((
                top,
                events.contains(EventKind::BackRequest),
                screen.config.prevent_back,
            )),
            _ => None,
        }
    }

    /// Sends a payload-less event to the engine.
    pub(crate) fn dispatch(&self, id: NodeId, kind: EventKind) {
        self.control.dispatch_event(id, kind, EventPayload::None);
    }

    /// Whether the user may pop the top screen of stack `id`.
    pub(crate) fn stack_can_pop(&self, id: NodeId) -> bool {
        if let Some(split) = self.splits.get(&id) {
            return self.compact_can_pop(split);
        }
        let Some(Slot {
            native: Native::Stack(stack),
            ..
        }) = self.slot(id)
        else {
            return false;
        };
        let top = stack
            .screens
            .iter()
            .rev()
            .find(|s| !stack.popped.contains(s))
            .and_then(|&s| match self.slot(s).map(|s| &s.native) {
                Some(Native::Screen(screen)) => {
                    Some(screen.config.gesture_enabled && !screen.config.prevent_back)
                }
                _ => None,
            });
        // Never while a push or pop is still animating.
        stack.nav.viewControllers().count() > 1
            && stack.nav.transitionCoordinator().is_none()
            && top.unwrap_or(true)
    }

    /// Whether `other` is a mounted view's own plain (non-activated, non-edge)
    /// pan gesture that accepts horizontal drags.
    pub(crate) fn is_horizontal_plain_pan(&self, other: &UIGestureRecognizer) -> bool {
        let Some(view) = other.view() else {
            return false;
        };
        let tag = view.tag();
        if tag < 0 {
            return false;
        }
        let Some(s) = self.slot(tag as NodeId) else {
            return false;
        };
        if !std::ptr::eq(s.native.view(), &*view) || s.pan_activation.is_some() {
            return false;
        }
        let is_slot_pan = s.gestures.pan.as_ref().is_some_and(|p| {
            let p: &UIGestureRecognizer = p;
            std::ptr::eq(p, other)
        });
        // Vertical-only pans (`pan_y` without `pan_x`) do not compete with a
        // horizontal swipe back.
        is_slot_pan && !(s.values.pan_x.is_none() && s.values.pan_y.is_some())
    }

    // --- Split views (`crate::split`) -------------------------------------

    /// The split whose compact stack shows stack `id`'s pages, while it is
    /// collapsed.
    fn collapsed_split_of(&self, id: NodeId) -> Option<NodeId> {
        let Some(Slot {
            native: Native::Stack(stack),
            ..
        }) = self.slot(id)
        else {
            return None;
        };
        let split = stack.split?;
        self.splits
            .get(&split)
            .filter(|s| s.collapsed)
            .map(|_| split)
    }

    /// The stacks of split `id`'s columns: in the column wrappers, the
    /// views before its container in column order (`nsh-base`'s
    /// `split_view.rs` renders them so), each its wrapper's first stack.
    fn split_column_stacks(&self, id: NodeId, triple: bool) -> [Option<NodeId>; 3] {
        let mut columns = [None; 3];
        let Some(container) = self.slot(id).map(|s| s.native.view().retain()) else {
            return columns;
        };
        let Some(parent) = container.superview() else {
            return columns;
        };
        let wrappers: Vec<Retained<UIView>> = parent
            .subviews()
            .iter()
            .take_while(|v| !std::ptr::eq::<UIView>(&**v, &*container))
            .filter(|v| v.tag() > 0 && self.slot(v.tag() as NodeId).is_some())
            .collect();
        let order: &[usize] = if triple { &[0, 1, 2] } else { &[0, 2] };
        for (wrapper, &column) in wrappers.iter().zip(order) {
            columns[column] = self.first_stack(wrapper);
        }
        columns
    }

    /// The first stack in `view`, breadth first.
    fn first_stack(&self, view: &UIView) -> Option<NodeId> {
        let mut pending = std::collections::VecDeque::from([view.retain()]);
        while let Some(view) = pending.pop_front() {
            let id = view.tag();
            if id > 0
                && let Some(Slot {
                    native: Native::Stack(_),
                    ..
                }) = self.slot(id as NodeId)
            {
                return Some(id as NodeId);
            }
            pending.extend(view.subviews().iter());
        }
        None
    }

    /// Brings split `id` up to date: its controller (made for the number of
    /// columns) and its parent, the stacks of its columns, where the
    /// columns' pages are (in the columns, or in its compact stack while it
    /// is collapsed), the app's visibility and the columns' sizes.
    fn sync_split(&mut self, id: NodeId) {
        let Some(mut split) = self.splits.remove(&id) else {
            return;
        };
        let controller = split.controller_for_columns(self.mtm, id, &self.shared);
        split.contain();
        split.apply_widths();
        // The columns: each the navigation controller of its stack.
        let wanted = self.split_column_stacks(id, split.triple);
        for column in 0..3 {
            if column == 1 && !split.triple {
                continue;
            }
            if wanted[column] == split.columns[column] {
                continue;
            }
            let old = split.columns[column].take();
            let nav = wanted[column].and_then(|new| match self.slot_mut(new) {
                Some(Slot {
                    native: Native::Stack(stack),
                    ..
                }) => {
                    stack.join_split(id);
                    Some(stack.nav.clone())
                }
                _ => None,
            });
            let vc = nav
                .as_deref()
                .map(|nav| -> &objc2_ui_kit::UIViewController { nav });
            controller.setViewController_forColumn(vc, crate::split::column(column));
            split.columns[column] = wanted[column];
            // The stack the column showed takes its navigation controller
            // back once the split let it go (not before: letting it go takes
            // the controller's view out of where it is).
            if let Some(old) = old
                && !wanted.contains(&Some(old))
            {
                if let Some(Slot {
                    native: Native::Stack(stack),
                    ..
                }) = self.slot_mut(old)
                {
                    stack.leave_split();
                }
                // Its pages go back to it, out of the compact stack too.
                self.dirty_stacks.push(old);
                self.dirty_stacks.push(id);
            }
            if let Some(new) = wanted[column] {
                // Its pages go where the split shows them.
                if split.collapsed
                    && let Some(Slot {
                        native: Native::Stack(stack),
                        ..
                    }) = self.slot(new)
                {
                    stack.detach_screens();
                }
                self.dirty_stacks.push(new);
                self.dirty_stacks.push(id);
            }
        }
        // Collapsed or expanded: the pages move between the columns and the
        // compact stack.
        let collapsed = controller.isCollapsed();
        if collapsed != split.collapsed {
            split.collapsed = collapsed;
            if collapsed {
                for &stack_id in split.columns.iter().flatten() {
                    if let Some(Slot {
                        native: Native::Stack(stack),
                        ..
                    }) = self.slot(stack_id)
                    {
                        stack.detach_screens();
                    }
                }
                split.compact_columns =
                    crate::split::compact_columns(split.requested, split.triple);
                split.applied = Some((split.requested, split.revision));
            } else {
                split.compact.detach_screens();
                // The expanded split shows the app's visibility again.
                split.applied = None;
                self.dirty_stacks
                    .extend(split.columns.iter().flatten().copied());
            }
            self.dirty_stacks.push(id);
        }
        // The app's visibility: the columns of the compact stack, or the
        // display mode.
        if split.collapsed {
            let request = (split.requested, split.revision);
            if split.applied != Some(request) {
                split.applied = Some(request);
                split.compact_columns =
                    crate::split::compact_columns(split.requested, split.triple);
                self.dirty_stacks.push(id);
            }
        } else {
            split.apply_visibility();
        }
        self.splits.insert(id, split);
        self.report_split_sizes(id);
    }

    /// Split `id` collapsed or expanded (its delegate, or a layout pass
    /// that found it so): the pages move, and the stacks follow.
    pub(crate) fn split_settle(&mut self, id: NodeId) {
        let Some(split) = self.splits.get(&id) else {
            return;
        };
        let moved = split
            .controller
            .as_ref()
            .is_some_and(|c| c.isCollapsed() != split.collapsed);
        if moved {
            self.shaders.revisit();
            self.finish_navigation();
        } else {
            self.report_split_sizes(id);
        }
    }

    /// Split `id` is about to show `mode`: what the user or the system
    /// shows is reported, not the app's own visibility applied, nor the
    /// system's choice while the window changes (or first shows the split)
    /// when the app leaves it to the system (`automatic`).
    pub(crate) fn split_display_mode(
        &mut self,
        id: NodeId,
        mode: objc2_ui_kit::UISplitViewControllerDisplayMode,
        system: bool,
    ) {
        // UIKit moves the columns itself: a shader in one goes on at once.
        self.shaders.revisit();
        let Some(split) = self.splits.get_mut(&id) else {
            return;
        };
        if split.collapsed {
            return;
        }
        let Some(shown) = crate::split::visibility_of(mode, split.triple) else {
            return;
        };
        if split.shown.replace(shown) == Some(shown) || shown == split.requested {
            return;
        }
        if system && split.requested == nsh_base::ColumnVisibility::Automatic {
            return;
        }
        self.control.dispatch_event(
            id,
            EventKind::NativeEvent,
            EventPayload::Native {
                name: "columnVisibilityChange".into(),
                data: shown.name().into(),
            },
        );
    }

    /// The display mode split `id` expands to (`None`: the one UIKit
    /// proposes).
    pub(crate) fn split_expanding_mode(
        &self,
        id: NodeId,
    ) -> Option<objc2_ui_kit::UISplitViewControllerDisplayMode> {
        self.splits.get(&id)?.expanding_mode()
    }

    /// A column of a split (stack `id`), or a split's compact stack (`id`
    /// the split), was laid out: the columns' sizes are reported.
    pub(crate) fn split_column_laid_out(&mut self, id: NodeId) {
        let split = if self.splits.contains_key(&id) {
            Some(id)
        } else {
            match self.slot(id) {
                Some(Slot {
                    native: Native::Stack(stack),
                    ..
                }) => stack.split,
                _ => None,
            }
        };
        if let Some(split) = split {
            self.report_split_sizes(split);
        }
    }

    /// Reports the size each column of split `id` lays its stack's pages
    /// out at (the compact stack's for each, while it is collapsed), when
    /// it changed.
    fn report_split_sizes(&mut self, id: NodeId) {
        let Some(split) = self.splits.get(&id) else {
            return;
        };
        let size_of = |nav: &objc2_ui_kit::UINavigationController| {
            nav.viewIfLoaded()
                .map(|v| v.bounds().size)
                .filter(|s| s.width > 0.0 && s.height > 0.0)
                .map(|s| (s.width as f32, s.height as f32))
        };
        let mut sizes = [None; 3];
        for (column, stack) in split.columns.iter().enumerate() {
            let Some(stack) = stack else { continue };
            sizes[column] = if split.collapsed {
                size_of(&split.compact.nav)
            } else {
                match self.slot(*stack) {
                    Some(Slot {
                        native: Native::Stack(stack),
                        ..
                    }) => size_of(&stack.nav),
                    _ => None,
                }
            };
        }
        if sizes == split.sizes {
            return;
        }
        let mut data = serde_json::Map::new();
        for (key, size) in ["sidebar", "content", "detail"].into_iter().zip(sizes) {
            if let Some((width, height)) = size {
                data.insert(
                    key.into(),
                    serde_json::json!({ "width": width, "height": height }),
                );
            }
        }
        if let Some(split) = self.splits.get_mut(&id) {
            split.sizes = sizes;
        }
        self.control.dispatch_event(
            id,
            EventKind::NativeEvent,
            EventPayload::Native {
                name: "layout".into(),
                data: nsh_core::JsonValue::Object(data),
            },
        );
    }

    /// Shows the pages of the columns collapsed split `id` shows in its
    /// compact stack: the sidebar's, then the content's and the detail's
    /// as far as the visibility (or the user's way back) goes. A change
    /// waits for a running transition, as a stack's does.
    fn reconcile_compact(&mut self, id: NodeId) {
        let Some(split) = self.splits.get(&id) else {
            return;
        };
        if !split.collapsed {
            return;
        }
        if let Some(coordinator) = split.compact.nav.transitionCoordinator() {
            if !self.deferred_stacks.contains(&id) {
                self.deferred_stacks.push(id);
                let shared = self.shared.clone();
                let done = RcBlock::new(
                    move |_: NonNull<
                        ProtocolObject<dyn UIViewControllerTransitionCoordinatorContext>,
                    >| { Self::finish_deferred(&shared, id) },
                );
                if !coordinator.animateAlongsideTransition_completion(None, Some(&done)) {
                    Self::finish_deferred(&self.shared, id);
                }
            }
            return;
        }
        let order: &[usize] = if split.triple { &[0, 1, 2] } else { &[0, 2] };
        let mut screens = Vec::new();
        for &column in order.iter().take(split.compact_columns) {
            let Some(Slot {
                native: Native::Stack(stack),
                ..
            }) = split.columns[column].and_then(|s| self.slot(s))
            else {
                continue;
            };
            for &s in stack.screens.iter().filter(|s| !stack.popped.contains(s)) {
                if let Some(Slot {
                    native: Native::Screen(screen),
                    ..
                }) = self.slot(s)
                {
                    screens.push((s, screen.controller.clone(), screen.config.animation));
                }
            }
        }
        // As a stack's change: the leaving page's animation and the
        // pages' transition shaders, the removed page's kept by
        // [`Mounter::remove_hosted`] under the split's id.
        let top = screens.last().map(|s| s.0);
        let leaving_id = compact_top(split);
        let leaving = leaving_id.and_then(|s| match self.slot(s).map(|s| &s.native) {
            Some(Native::Screen(screen)) => Some(screen.config.animation),
            _ => None,
        });
        let recorded = self
            .leaving_screens
            .remove(&id)
            .filter(|l| Some(l.id) == leaving_id);
        let leaving = leaving.or(recorded.as_ref().map(|l| l.animation));
        let shaders = if reduce_motion() {
            (None, None)
        } else {
            (
                top.and_then(|id| self.nav_shaders.get(&id)),
                leaving_id
                    .and_then(|id| self.nav_shaders.get(&id))
                    .or(recorded.as_ref().and_then(|l| l.shader.as_ref())),
            )
        };
        let scale = self.display_scale();
        let motion = self.batch_motion;
        let overlays = &mut self.shaders;
        split
            .compact
            .reconcile(&screens, leaving, shaders, motion, |view, shader, pops| {
                let Some(window) = view.window() else {
                    return false;
                };
                let rect = view.convertRect_toView(view.bounds(), Some(&window));
                overlays.nav_overlay(id, &window, rect, scale, shader, pops)
            });
        split.compact.sync_bottom_bar();
    }

    /// Split `id`'s compact stack finished a transition: a page the user
    /// left that is not its stack's first is reported to it as a native
    /// pop; going back past a column's first page shows the column before
    /// (`compactColumnChange`), and its stack keeps its pages.
    fn compact_did_show(&mut self, id: NodeId) {
        let Some(split) = self.splits.get(&id) else {
            return;
        };
        let shown: Vec<NodeId> = split
            .compact
            .nav
            .viewControllers()
            .iter()
            .filter_map(|c| c.downcast::<crate::navigation::ScreenController>().ok())
            .map(|c| c.screen_id())
            .collect();
        let gone: Vec<NodeId> = split
            .compact
            .applied
            .borrow()
            .iter()
            .copied()
            .filter(|s| !shown.contains(s))
            .collect();
        if gone.is_empty() {
            return;
        }
        *split.compact.applied.borrow_mut() = shown.clone();
        let top = gone.last().copied();
        let first_of = |stack: NodeId| match self.slot(stack) {
            Some(Slot {
                native: Native::Stack(stack),
                ..
            }) => stack
                .screens
                .iter()
                .find(|s| !stack.popped.contains(s))
                .copied(),
            _ => None,
        };
        let popped: Vec<(NodeId, NodeId)> = gone
            .iter()
            .filter_map(|&s| {
                let stack = *self.hosts.get(&s)?;
                (first_of(stack) != Some(s)).then_some((stack, s))
            })
            .collect();
        // The columns still shown: those whose first page is.
        let order: &[usize] = if split.triple { &[0, 1, 2] } else { &[0, 2] };
        let still = order
            .iter()
            .take(split.compact_columns)
            .take_while(|&&column| {
                split.columns[column]
                    .and_then(first_of)
                    .is_none_or(|first| shown.contains(&first))
            })
            .count();
        let went_back = still < split.compact_columns && still > 0;
        for &(stack, screen) in &popped {
            if let Some(Slot {
                native: Native::Stack(stack),
                ..
            }) = self.slot_mut(stack)
            {
                stack.popped.push(screen);
            }
            self.dismiss_popped(screen, Some(screen) == top);
        }
        if went_back {
            if let Some(split) = self.splits.get_mut(&id) {
                split.compact_columns = still;
            }
            self.control.dispatch_event(
                id,
                EventKind::NativeEvent,
                EventPayload::Native {
                    name: "compactColumnChange".into(),
                    data: nsh_core::JsonValue::from(still - 1),
                },
            );
        }
    }

    /// Whether the user may go back in `split`'s compact stack: below its
    /// top page there is one, no transition runs, and the page allows it.
    fn compact_can_pop(&self, split: &crate::split::SplitHost) -> bool {
        let nav = &split.compact.nav;
        let allowed = compact_top(split).and_then(|s| match self.slot(s).map(|s| &s.native) {
            Some(Native::Screen(screen)) => {
                Some(screen.config.gesture_enabled && !screen.config.prevent_back)
            }
            _ => None,
        });
        nav.viewControllers().count() > 1
            && nav.transitionCoordinator().is_none()
            && allowed.unwrap_or(true)
    }

    /// Node `id` was deleted: if it was a split's, the split lets its
    /// columns go (their stacks take back their navigation controllers and
    /// pages).
    fn split_deleted(&mut self, id: NodeId) {
        let Some(mut split) = self.splits.remove(&id) else {
            return;
        };
        split.compact.detach_screens();
        for &stack in split.columns.iter().flatten() {
            if let Some(Slot {
                native: Native::Stack(host),
                ..
            }) = self.slot_mut(stack)
            {
                host.leave_split();
            }
            self.dirty_stacks.push(stack);
        }
        split.release();
        self.deferred_stacks.retain(|&s| s != id);
    }

    /// Properties of a web view or video.
    fn set_native_props(&mut self, id: NodeId, props: nsh_core::NativeProps) {
        use nsh_core::NativeProps as P;
        let mut poster = None;
        {
            let Some(s) = self.slot_mut(id) else { return };
            match (&mut s.native, props) {
                (Native::Web(v), P::WebView(p)) => v.configure(*p),
                (Native::Video(v), P::Video(p)) => {
                    v.configure(*p);
                    poster = v.take_poster_request();
                }
                _ => {}
            }
        }
        if let Some(uri) = poster {
            self.load_video_poster(id, &uri);
        }
    }

    /// Loads video `id`'s poster at the video's display size.
    fn load_video_poster(&mut self, id: NodeId, uri: &str) {
        let (size, mode) = {
            let Some(s) = self.slot(id) else { return };
            let Native::Video(v) = &s.native else { return };
            (v.view.bounds().size, v.poster_mode())
        };
        let scale = self.display_scale();
        let max_pixels = (size.width.max(size.height) * scale).ceil() as u32;
        // A poster that fills the video decodes as such an image does.
        let cover = (crate::image::fills(mode) && max_pixels > 0).then(|| {
            (
                crate::image::display_pixels(size.width, scale, 1.0),
                crate::image::display_pixels(size.height, scale, 1.0),
            )
        });
        let key = crate::image::ImageLoader::key(uri, max_pixels, cover, Default::default());
        match self
            .images
            .request(id, uri, None, max_pixels, cover, scale, Default::default())
        {
            crate::image::Request::Ready(decoded) => {
                if let Some(s) = self.slot_mut(id)
                    && let Native::Video(v) = &mut s.native
                {
                    v.show_poster(decoded.image, mode);
                }
            }
            crate::image::Request::Pending => {
                if let Some(s) = self.slot_mut(id) {
                    s.poster_key = Some(key.into());
                }
            }
        }
    }

    /// Touch, accessibility and test properties.
    fn set_view_props(&mut self, id: NodeId, props: ViewProps) {
        let (control, mtm, target) = (self.control.clone(), self.mtm, self.target.clone());
        let native_id = props.native_id.clone();
        let edge_element = props.scroll_edge_element;
        let Some(s) = self.slot_mut(id) else { return };
        s.key_capture = props.key_capture.clone();
        s.disabled = props.accessibility.state.disabled;
        if let Native::Input(input) = &s.native {
            input.set_disabled(props.disabled);
        }
        s.key_parent = props.key_parent;
        s.long_press_delay = props.long_press_delay;
        s.pan_scroll_handoff = props.pan_scroll_handoff;
        if let Some(pan) = &s.gestures.pan {
            pan.setMaximumNumberOfTouches(if props.pan_scroll_handoff {
                1
            } else {
                usize::MAX
            });
        }
        let activation = props.pan_activation;
        // The view's own pan follows the activation: a different one may
        // need a different recognizer.
        if s.pan_activation != activation {
            s.pan_activation = activation;
            if let Some(old) = s.gestures.pan.take() {
                let view = s.native.view();
                view.removeGestureRecognizer(&old);
                let pan = new_pan(mtm, &target, activation, s.pan_scroll_handoff);
                view.addGestureRecognizer(&pan);
                s.gestures.pan = Some(pan);
            }
        }
        let gated = nsh_core::input::gate_activation(&s.values, s.events, activation);
        sync_gate(&mut s.gestures.gate, s.native.view(), gated, mtm);
        if let Some(press) = &s.gestures.press {
            press.set_long_press_delay(props.long_press_delay);
        }
        // Only views that keep their props (which texts below look up).
        let area =
            (props.selectable_view && s.native.nsh().is_some()).then(|| s.native.view().retain());
        let was_area = self.areas.iter().any(|(a, _)| *a == id);
        let Some(s) = self.slot_mut(id) else { return };
        match s.native.nsh() {
            Some(view) => {
                view.set_props(props, &control);
                view.set_target(&target);
                view.update_focus_tap(&target);
            }
            None => {
                // Scroll views and inputs: only what UIKit offers directly.
                use objc2_ui_kit::{NSObjectUIAccessibility, UIAccessibilityIdentification};
                let view = s.native.view();
                let accessibility_view = s.native.accessibility_view();
                let test_id = props
                    .test_id
                    .as_deref()
                    .map(objc2_foundation::NSString::from_str);
                accessibility_view.setAccessibilityIdentifier(test_id.as_deref());
                let label = props
                    .accessibility
                    .label
                    .as_deref()
                    .map(objc2_foundation::NSString::from_str);
                accessibility_view.setAccessibilityLabel(label.as_deref(), mtm);
                view.setAccessibilityElementsHidden(props.accessibility.hidden, mtm);
                // An input that is no target lets touches through to the
                // views below it (an editor's hidden input at its caret,
                // over the selection's handles); it stays able to become
                // the first responder and take typed text.
                if let Native::Input(input) = &s.native {
                    input.set_accessibility_help(&props.accessibility);
                    input.set_accessibility_value(mtm, props.accessibility.value.as_ref());
                }
                if matches!(s.native, Native::Input(_)) {
                    view.setUserInteractionEnabled(!matches!(
                        props.pointer_events,
                        nsh_core::PointerEvents::None | nsh_core::PointerEvents::BoxNone
                    ));
                }
            }
        }
        // After the props: the texts below read whether they are in an area.
        match (area, was_area) {
            (Some(view), false) => {
                let listens = self
                    .slot(id)
                    .is_some_and(|s| s.events.contains(EventKind::SelectionChange));
                let area = crate::selectable_view::AreaResponder::attach(
                    &view,
                    mtm,
                    self.control.clone(),
                    id,
                    listens,
                );
                self.areas.push((id, area));
            }
            (None, true) => {
                if let Some(i) = self.areas.iter().position(|(a, _)| *a == id) {
                    self.areas.remove(i).1.detach();
                }
            }
            _ => {}
        }
        // A scroll view the host may watch by its `nativeID`.
        if let Some(Slot {
            native: Native::Scroll(scroll),
            ..
        }) = self.slot(id)
        {
            let scroll = scroll.clone();
            self.scrolls
                .props(&self.scroll_watchers, id, &scroll, &self.target, native_id);
        }
        self.set_scroll_edge_element(id, edge_element);
    }

    /// `ios={{ scrollEdgeElement }}`: the view shapes the edge effect of
    /// the scroll view it names (`crate::scroll_edge`).
    fn set_scroll_edge_element(
        &mut self,
        id: NodeId,
        element: Option<nsh_core::ScrollEdgeElement>,
    ) {
        let scroll = element.and_then(|e| match self.slot(e.scroll_view) {
            Some(Slot {
                native: Native::Scroll(scroll),
                ..
            }) => Some((e.scroll_view, scroll.clone(), e.edge)),
            _ => None,
        });
        let named = scroll.as_ref().map(|&(node, _, edge)| (node, edge));
        let Some(s) = self.slot_mut(id) else { return };
        if named == s.edge_named {
            return;
        }
        let old = std::mem::replace(&mut s.edge_named, named);
        let view = s.native.view().retain();
        crate::scroll_edge::set(
            &view,
            &mut s.edge_element,
            scroll.as_ref().map(|(_, scroll, edge)| (&**scroll, *edge)),
        );
        if let Some((node, edge)) = old {
            self.unname_edge(node, edge);
        }
        if let Some((node, edge)) = named {
            self.name_edge(node, edge);
        }
    }

    /// One more view names `edge` of scroll view `node`: the first makes it
    /// soft.
    fn name_edge(&mut self, node: NodeId, edge: nsh_core::ScrollEdge) {
        if let Some(named) = self
            .soft_edges
            .iter_mut()
            .find(|(n, e, _)| (*n, *e) == (node, edge))
        {
            named.2 += 1;
            return;
        }
        self.soft_edges.push((node, edge, 1));
        if let Some(Slot {
            native: Native::Scroll(scroll),
            ..
        }) = self.slot(node)
        {
            crate::scroll_edge::set_style(scroll, edge, true);
        }
    }

    /// A view stops naming `edge` of scroll view `node`: once none does,
    /// the edge gets its automatic style back.
    fn unname_edge(&mut self, node: NodeId, edge: nsh_core::ScrollEdge) {
        let Some(i) = self
            .soft_edges
            .iter()
            .position(|(n, e, _)| (*n, *e) == (node, edge))
        else {
            return;
        };
        self.soft_edges[i].2 -= 1;
        if self.soft_edges[i].2 > 0 {
            return;
        }
        self.soft_edges.swap_remove(i);
        if let Some(Slot {
            native: Native::Scroll(scroll),
            ..
        }) = self.slot(node)
        {
            crate::scroll_edge::set_style(scroll, edge, false);
        }
    }

    /// Deleted node `id` no longer names an edge, and nothing names the
    /// edges of it any more (a new view may take its id).
    fn edges_deleted(&mut self, id: NodeId, named: Option<(NodeId, nsh_core::ScrollEdge)>) {
        if let Some((node, edge)) = named {
            self.unname_edge(node, edge);
        }
        if self.soft_edges.iter().any(|(n, ..)| *n == id) {
            self.soft_edges.retain(|(n, ..)| *n != id);
            for (_, s) in self.views.iter_mut() {
                if s.edge_named.is_some_and(|(n, _)| n == id) {
                    s.edge_named = None;
                }
            }
        }
    }

    /// Only the label of the view's props changed.
    fn set_accessibility_label(&mut self, id: NodeId, label: Option<std::sync::Arc<str>>) {
        let mtm = self.mtm;
        let Some(s) = self.slot(id) else { return };
        match s.native.nsh() {
            Some(view) => view.set_accessibility_label(label),
            None => {
                use objc2_ui_kit::NSObjectUIAccessibility;
                let label = label.as_deref().map(objc2_foundation::NSString::from_str);
                s.native
                    .accessibility_view()
                    .setAccessibilityLabel(label.as_deref(), mtm);
            }
        }
    }

    /// Give a tapped `focusable` view that takes no presses keyboard focus.
    /// An input using the software keyboard keeps focus so the layout stays
    /// in place under the finger, unless the view takes text itself: then the
    /// keyboard stays for it.
    pub(crate) fn focus_node(&mut self, id: NodeId) {
        if let Some(slot) = self.slot(id)
            && (!self.typing() || slot.events.contains(EventKind::TextInput))
            && let Some(view) = slot.native.focus_view()
            && view.is_focus_stop()
            && view.becomeFirstResponder()
        {
            crate::keyboard::request_focus(view);
        }
    }

    /// A finger went down on (or left) a pressable view, whose pressed look
    /// stays for `hold` more.
    pub(crate) fn press_changed(
        &mut self,
        id: NodeId,
        pressed: bool,
        hold: Option<Duration>,
        at: PressAt,
    ) {
        let states = self.change_state(id, nsh_core::tailwind::state::PRESSED, pressed);
        match (states, hold) {
            (Some(states), Some(hold)) => self.control.release_states_after(id, states, hold),
            (Some(states), None) => self.control.set_states(id, states),
            (None, _) => {}
        }
        let Some(s) = self.slot(id) else { return };
        let event = if pressed {
            EventKind::PressDown
        } else {
            EventKind::PressUp
        };
        // A tap gives a control (a button, a select's trigger, a switch) no
        // keyboard focus, as UIKit's controls and Safari give none: with a
        // hardware keyboard, Return and Space stay the app's shortcuts
        // instead of pressing the control last tapped. A `focusable` view
        // that takes no presses takes it from its focus tap
        // (`handleFocusTap:`).
        if s.events.contains(event) {
            let payload = self.press_payload(id, at);
            self.control.dispatch_event(id, event, payload);
        }
    }

    /// Whether the software keyboard is up for the focused input: a touch
    /// on a control leaves it there, as UIKit's controls do, so the
    /// keyboard stays and the layout does not move under the finger.
    pub(crate) fn typing(&self) -> bool {
        self.focused.is_some() && self.keyboard > 0.0
    }

    /// A press event on pressable text span `node` of text view `view`.
    pub(crate) fn link_event(&mut self, node: NodeId, kind: EventKind, view: NodeId, at: PressAt) {
        let payload = self.press_payload(view, at);
        self.control.dispatch_event(node, kind, payload);
    }

    /// The payload of a press on view `id` (for a text's span, its text's
    /// view).
    fn press_payload(&self, id: NodeId, at: PressAt) -> EventPayload {
        let Some(view) = self.slot(id).map(|s| s.native.view().retain()) else {
            return EventPayload::None;
        };
        let (position, page_position) = self.pointer_positions(&view, at.in_window);
        EventPayload::Press(nsh_core::PressEvent {
            position,
            page_position,
            modifiers: key_modifiers(at.modifiers),
            clicks: at.clicks,
        })
    }

    /// Presses the element the app put in a header slot (`leading`: the
    /// left one), as a tap on a system bar button does: the first view
    /// inside the slot that takes a press (the one made first), resolved now
    /// (the slot's content arrives after the button is made). A slot with
    /// none takes no press.
    pub(crate) fn press_header(&mut self, screen: NodeId, leading: bool) {
        let Some(Slot {
            native: Native::Screen(host),
            ..
        }) = self.slot(screen)
        else {
            return;
        };
        let Some(slot_node) = (if leading {
            host.config.left
        } else {
            host.config.right
        }) else {
            return;
        };
        let Some(container) = self.slot(slot_node).map(|s| s.native.view().retain()) else {
            return;
        };
        let mut found = None;
        for (index, slot) in self.views.iter() {
            if !slot.events.contains(EventKind::Press) {
                continue;
            }
            let id = index as NodeId;
            if let Some(view) = self.slot(id).map(|s| s.native.view().retain())
                && view != container
                && view.isDescendantOfView(&container)
            {
                found = Some(id);
                break;
            }
        }
        if let Some(node) = found {
            self.control
                .dispatch_event(node, EventKind::Press, EventPayload::None);
        }
    }

    /// An `ios.headerLeftItems` / `ios.headerRightItems` press or menu
    /// action: the root's
    /// [`EventKind::Menu`] with the item's numeric id.
    pub(crate) fn menu_id_event(&self, id: u32, lifetime: Option<Arc<MenuLifetime>>) {
        self.control.dispatch_header_action(id, lifetime);
    }

    /// The finger lifted on a pressable view.
    pub(crate) fn pressed(&mut self, id: NodeId, at: PressAt) {
        if let Some(s) = self.slot(id)
            && s.events.contains(EventKind::Press)
        {
            let payload = self.press_payload(id, at);
            self.control.dispatch_event(id, EventKind::Press, payload);
        }
    }

    /// A press was held for half a second.
    pub(crate) fn long_pressed(&mut self, id: NodeId, at: PressAt) {
        if let Some(s) = self.slot(id)
            && s.events.contains(EventKind::LongPress)
        {
            let payload = self.press_payload(id, at);
            self.control
                .dispatch_event(id, EventKind::LongPress, payload);
        }
    }

    /// Whether a drag on view `id` moving at `velocity` may start: a pan
    /// with only a horizontal (or vertical) value waits for a mostly
    /// horizontal (vertical) movement, so it coexists with scrolling. A pan
    /// with a `panActivation` begins as the activation activates instead.
    pub(crate) fn pan_should_begin(&self, id: NodeId, velocity: CGPoint) -> bool {
        let Some(s) = self.slot(id) else { return true };
        if s.pan_activation.is_some() {
            return true;
        }
        match (s.values.pan_x.is_some(), s.values.pan_y.is_some()) {
            (true, false) => velocity.x.abs() > velocity.y.abs(),
            (false, true) => velocity.y.abs() > velocity.x.abs(),
            _ => true,
        }
    }

    /// A cooperating pan sees only scrolls between its view and the touch,
    /// never a scroll elsewhere in the sheet or behind its backdrop. `down`
    /// is where the pan's first finger goes down (window points), when this
    /// touch is that finger.
    pub(crate) fn pan_touch(&mut self, id: NodeId, touched: &UIView, down: Option<CGPoint>) {
        let Some(s) = self.slot_mut(id) else { return };
        if let Some(down) = down {
            s.pan_down = down;
        }
        s.pan_scroll = None;
        if !s.pan_scroll_handoff {
            return;
        }
        let panel = s.native.view();
        let mut current = Some(touched.retain());
        while let Some(view) = current {
            if &*view == panel {
                break;
            }
            if let Some(scroll) = view.downcast_ref::<UIScrollView>()
                && scroll.isScrollEnabled()
                && (scroll.contentSize().height > scroll.bounds().size.height
                    || scroll.alwaysBounceVertical())
            {
                s.pan_scroll = Some(PanScroll {
                    view: scroll.retain(),
                    offset: (scroll.contentOffset().y + scroll.adjustedContentInset().top).max(0.0)
                        as f32,
                    started: false,
                });
                break;
            }
            current = view.superview();
        }
    }

    /// Sharing is restricted to the touched descendant's scroll pan.
    pub(crate) fn pan_shares_scroll(
        &self,
        pan: &UIGestureRecognizer,
        other: &UIGestureRecognizer,
    ) -> bool {
        let Some(view) = pan.view() else { return false };
        let Some(s) = self.slot(view.tag() as NodeId) else {
            return false;
        };
        s.pan_scroll_handoff
            && s.gestures
                .pan
                .as_deref()
                .is_some_and(|own| std::ptr::eq(own as &UIGestureRecognizer, pan))
            && s.pan_scroll.as_ref().is_some_and(|scroll| {
                std::ptr::eq(
                    &*scroll.view.panGestureRecognizer() as &UIGestureRecognizer,
                    other,
                )
            })
    }

    /// Keep the native scroll at its top while the panel consumes the
    /// remaining drag. This also prevents rubber banding under the panel.
    pub(crate) fn pan_scroll_offset(&self, scroll: &UIScrollView, offset: CGPoint) -> CGPoint {
        let mut current = scroll.superview();
        while let Some(view) = current {
            if let Some(s) = self.slot(view.tag() as NodeId)
                && s.pan_scroll_handoff
                && let Some(touched) = &s.pan_scroll
                && &*touched.view == scroll
                && let Some(pan) = &s.gestures.pan
                && (matches!(
                    pan.state(),
                    UIGestureRecognizerState::Began | UIGestureRecognizerState::Changed
                ) || pan.state() == UIGestureRecognizerState::Ended && scroll.isDragging())
            {
                let t = pan.translationInView(view.superview().as_deref());
                if t.y as f32 > touched.offset {
                    return CGPoint::new(offset.x, -scroll.adjustedContentInset().top);
                }
            }
            current = view.superview();
        }
        offset
    }

    /// A drag on a view: moves its pan values natively and reports start
    /// and end (with velocity) to JS.
    pub(crate) fn pan(
        &mut self,
        id: NodeId,
        state: UIGestureRecognizerState,
        t: CGPoint,
        v: CGPoint,
    ) {
        let Some(s) = self.slot(id) else { return };
        let (values, events) = (s.values, s.events);
        let origin = self.pointer_positions(s.native.view(), s.pan_down).1;
        let payload = |m: &Self| {
            if state == UIGestureRecognizerState::Cancelled {
                EventPayload::PanCancelled {
                    translation: point(Points(t.x as f32), Points(t.y as f32)),
                    velocity_x: v.x as f32,
                    velocity_y: v.y as f32,
                    value_x: values.pan_x.map(|n| Points(m.animator.value(n))),
                    value_y: values.pan_y.map(|n| Points(m.animator.value(n))),
                    origin,
                }
            } else {
                EventPayload::Pan {
                    translation: point(Points(t.x as f32), Points(t.y as f32)),
                    velocity_x: v.x as f32,
                    velocity_y: v.y as f32,
                    value_x: values.pan_x.map(|n| Points(m.animator.value(n))),
                    value_y: values.pan_y.map(|n| Points(m.animator.value(n))),
                    origin,
                }
            }
        };
        if state == UIGestureRecognizerState::Began {
            // Grabbing an animating value stops it where it is.
            let x = values.pan_x.map_or(0.0, |n| self.animator.value(n));
            let y = values.pan_y.map_or(0.0, |n| self.animator.value(n));
            if let Some(s) = self.slot_mut(id) {
                (s.gesture_start[0], s.gesture_start[1]) = (x, y);
            }
            let deferred = self.slot(id).is_some_and(|s| s.pan_scroll.is_some());
            if events.contains(EventKind::PanStart) && !deferred {
                self.control
                    .dispatch_event(id, EventKind::PanStart, payload(self));
            }
        }
        if matches!(
            state,
            UIGestureRecognizerState::Began | UIGestureRecognizerState::Changed
        ) {
            let start = self.slot(id).map_or([0.0; 4], |s| s.gesture_start);
            if let Some(n) = values.pan_x {
                self.animator.set(n, start[0] + t.x as f32);
            }
            if let Some(n) = values.pan_y {
                let y = self.slot(id).and_then(|s| s.pan_scroll.as_ref()).map_or(
                    start[1] + t.y as f32,
                    |scroll| {
                        // From where the value was (a sheet resting at a
                        // detent stands below 0): only the downward
                        // distance the scroll left over moves it.
                        start[1] + (t.y as f32 - scroll.offset).max(0.0)
                    },
                );
                let begins = y != start[1]
                    && self
                        .slot_mut(id)
                        .and_then(|s| s.pan_scroll.as_mut())
                        .is_some_and(|scroll| !std::mem::replace(&mut scroll.started, true));
                if begins && events.contains(EventKind::PanStart) {
                    self.control
                        .dispatch_event(id, EventKind::PanStart, payload(self));
                }
                self.animator.set(n, y);
                if let Some(scroll) = self.slot(id).and_then(|s| s.pan_scroll.as_ref()) {
                    let offset = scroll.view.contentOffset();
                    let clamped = self.pan_scroll_offset(&scroll.view, offset);
                    if clamped != offset {
                        scroll.view.setContentOffset(clamped);
                    }
                }
            }
            self.apply_animations(AnimSource::Gesture);
        }
        let ended = matches!(
            state,
            UIGestureRecognizerState::Ended | UIGestureRecognizerState::Cancelled
        );
        if ended && events.contains(EventKind::PanEnd) {
            self.control
                .dispatch_event(id, EventKind::PanEnd, payload(self));
        }
        self.report_finished();
        if ended {
            self.flush_preview_gesture_nodes();
        }
    }

    /// A pinch (`rotation` false, `amount` the scale) or a two-finger
    /// rotation (`amount` in radians) on a view.
    pub(crate) fn transform_gesture(
        &mut self,
        id: NodeId,
        rotation: bool,
        state: UIGestureRecognizerState,
        amount: f64,
        velocity: f64,
    ) {
        let Some(s) = self.slot(id) else { return };
        let (node, events) = if rotation {
            (s.values.rotation, s.events)
        } else {
            (s.values.pinch, s.events)
        };
        let slot_index = if rotation { 3 } else { 2 };
        // Degrees for rotations, like `transform: [{ rotate }]`.
        let (amount, velocity) = if rotation {
            (amount.to_degrees(), velocity.to_degrees())
        } else {
            (amount, velocity)
        };
        let (start_event, end_event, key) = if rotation {
            (EventKind::RotationStart, EventKind::RotationEnd, "rotation")
        } else {
            (EventKind::PinchStart, EventKind::PinchEnd, "scale")
        };
        let payload = || {
            EventPayload::Map(vec![
                (key, PayloadValue::Number(amount)),
                ("velocity", PayloadValue::Number(velocity)),
            ])
        };
        if state == UIGestureRecognizerState::Began {
            let start = node.map_or(if rotation { 0.0 } else { 1.0 }, |n| self.animator.value(n));
            if let Some(s) = self.slot_mut(id) {
                s.gesture_start[slot_index] = start;
            }
            if events.contains(start_event) {
                self.control.dispatch_event(id, start_event, payload());
            }
        }
        if matches!(
            state,
            UIGestureRecognizerState::Began | UIGestureRecognizerState::Changed
        ) && let Some(n) = node
        {
            let start = self.slot(id).map_or(0.0, |s| s.gesture_start[slot_index]);
            let value = if rotation {
                start + amount as f32
            } else {
                start * amount as f32
            };
            self.animator.set(n, value);
            self.apply_animations(AnimSource::Gesture);
        }
        let ended = matches!(
            state,
            UIGestureRecognizerState::Ended | UIGestureRecognizerState::Cancelled
        );
        if ended && events.contains(end_event) {
            self.control.dispatch_event(id, end_event, payload());
        }
        self.report_finished();
        if ended {
            self.flush_preview_gesture_nodes();
        }
    }

    /// JS waits for a display frame (`requestAnimationFrame`).
    pub(crate) fn request_frame(&self) {
        self.frame_requested.set(true);
        self.frame_link.set_running(true);
    }

    #[cfg(test)]
    pub(crate) fn frame_link_paused(&self) -> bool {
        self.frame_link.is_paused()
    }

    /// The surface's scene went to the background, or came back: none of
    /// the surface's display links fires meanwhile
    /// ([`crate::animation::Link::suspend`]).
    pub(crate) fn suspend(&mut self, suspended: bool) {
        self.animator.suspend(suspended);
        self.frame_link.suspend(suspended);
        self.shaders.suspend(suspended);
        self.gpu.suspend(suspended);
        self.text_colors.suspend(suspended);
        if let Some(fps) = &self.fps {
            fps.suspend(suspended);
        }
    }

    /// The frame link fired.
    pub(crate) fn frame(&mut self) {
        self.frame_link.set_running(false);
        if self.frame_requested.replace(false) {
            self.control.frame();
        }
        if let Some(id) = self.backdrop_waiting.take()
            && let Some(slot) = self.slot(id)
            && slot.parent == Some(nsh_core::ROOT_ID)
        {
            let layer = slot.native.view().layer();
            if coverage_animation(&layer) == Some(CoverageAnimation::Finite) {
                self.wait_for_backdrop(Some(id));
            } else {
                self.follow_background();
            }
        }
    }

    /// The shaders' display link fired.
    pub(crate) fn shader_frame(&mut self) {
        self.shaders.frame(&self.control);
    }

    /// The GPU views' display link fired.
    pub(crate) fn gpu_frame(&mut self) {
        self.gpu.frame(&self.control);
    }

    /// A GPU view woke from outside the display link ([`nsh_engine::gpu::GpuViews::on_ready`]).
    pub(crate) fn gpu_ready(&mut self) {
        self.gpu.ready(&self.control);
    }

    /// The app went to the background: the shaders let go of their
    /// picture canvases ([`crate::shader::Shaders::trim`]).
    pub(crate) fn trim_shaders(&mut self) {
        self.shaders.trim();
    }

    /// The web view kept ready goes, with its processes.
    pub(crate) fn clear_spare_web(&mut self) {
        self.spare_web.clear();
    }

    /// The GPU device the shaders asked for opened (`None`: there is none,
    /// which the app hears: `shadersAvailable()`).
    pub(crate) fn shaders_opened(&mut self, renderer: Option<nsh_engine::shader::Renderer>) {
        if self.shaders.opened(renderer) {
            self.control.shaders_unavailable();
        }
    }

    /// The display link of texts whose color transitions fired.
    pub(crate) fn text_color_frame(&mut self) {
        self.text_colors.frame();
    }

    /// Shader view `id` follows its frame and corners.
    fn layout_shader(&mut self, id: NodeId) {
        let scale = self.display_scale();
        if let Some(s) = self.views.get(id as usize) {
            self.shaders.layout(id, &s.style, scale);
        }
    }

    /// Screen shaders hosted on `root` follow its UIKit bounds.
    pub(crate) fn root_shader_layout(&mut self, root: &UIView) {
        let scale = self.display_scale();
        self.shaders.root_layout(root, scale);
    }

    /// GPU view `id` (if it is one) follows its frame and corners.
    fn layout_gpu(&mut self, id: NodeId) {
        if !self.gpu.has(id) {
            return;
        }
        let scale = self.display_scale();
        if let Some(s) = self.views.get(id as usize) {
            self.gpu.resized(id, &s.style, scale);
        }
    }

    /// The root's children leave the container screen shaders draw them
    /// from once no screen shader is left.
    fn release_root_effect(&mut self) {
        if self.shaders.any_screen() {
            return;
        }
        if let Some(root) = self.slot_mut(nsh_core::ROOT_ID) {
            let view = root.native.view().retain();
            root.decor.set_effect(&view, false);
        }
    }

    /// The bound uniforms of shader view `id` onto its shader.
    fn push_shader_args(&mut self, id: NodeId) {
        if let Some(s) = self.views.get_mut(id as usize)
            && self.shaders.has(id)
        {
            s.applied.shader_args.clear();
            update_shader_args(s, &self.animator);
            self.shaders
                .set_args(id, s.applied.shader_args.iter().copied());
        }
    }

    /// Whether an animated frame puts view `id` in its place at once: it is
    /// new in this batch, and the core did not place it where a move starts.
    fn appears(&self, id: NodeId) -> bool {
        self.created.contains(&id) && !self.placed.contains(&id)
    }

    /// Lays out the inputs this batch created, before it animates a frame:
    /// UIKit lays out what is in a view as it resizes it in a property
    /// animator, and a text field laid out for the first time there has its
    /// text slide in from its edge.
    ///
    /// Not those of a page or modal that does not show yet: laying one out
    /// lays out the views around it too, up to a controller's, which would
    /// report its size before UIKit presents it.
    fn lay_out_new_inputs(&mut self) {
        for id in std::mem::take(&mut self.new_inputs) {
            if let Some(s) = self.slot(id) {
                let view = s.native.view();
                // The tests' views are in no window.
                if view.window().is_none() && !cfg!(test) {
                    continue;
                }
                let view = view.retain();
                let lay_out = block2::RcBlock::new(move || view.layoutIfNeeded());
                UIView::performWithoutAnimation(&lay_out, self.mtm);
            }
        }
    }

    /// Fades or grows in the views a layout animation created.
    fn animate_appearing(
        &mut self,
        animation: &LayoutAnimation,
        previews: Option<&crate::system_context_menu::ActivePreviews>,
    ) {
        let Some(t) = animation.create else { return };
        for &id in &self.created {
            let Some(s) = self.slot(id) else { continue };
            let view = s.native.view();
            if view.superview().is_none() {
                continue;
            }
            match t.property {
                LayoutProperty::Opacity => view.setAlpha(0.0),
                LayoutProperty::Scale => view
                    .layer()
                    .setTransform(scaled_transform(&view.layer().transform(), 0.01)),
            }
            let (target, alpha, transform) = (
                view.retain(),
                dynamic_opacity(s, &self.animator) as CGFloat,
                dynamic_transform(s, &self.animator),
            );
            let run_ms = animate(
                &t,
                &self.keyboard_motion,
                view,
                self.mtm,
                move || {
                    target.setAlpha(alpha);
                    target.layer().setTransform(transform);
                },
                None,
            );
            if let Some(previews) = previews
                && let Some(settle) =
                    crate::system_context_menu::animation_settle_delay(t.delay_ms, run_ms as f32)
            {
                previews.mark_view_settled_after(view, settle);
            }
        }
    }

    /// A frame of `id` that animates (`animates`) or not comes with
    /// `content` (`MountItem::FrameContent`): when it moves, its children
    /// follow it ([`Decor::follow`]) until the move ends
    /// ([`Mounter::content_followed`]); any other frame ends a move's.
    /// Shaped at the current size, before the frame moves, so the layers
    /// this adds move along with it ([`Decor::apply_along`]). The mode,
    /// the size the children are laid out at, and the move's number.
    fn follow_content(
        &mut self,
        id: NodeId,
        content: Option<(NodeId, nsh_core::SharedResize, nsh_core::Size<Points>)>,
        animates: bool,
    ) -> Option<(nsh_core::SharedResize, nsh_core::Size<Points>, u64)> {
        let appears = self.appears(id);
        let s = self.views.get_mut(id as usize)?;
        let view = s.native.view();
        // As the frame handler decides that the view moves.
        let moves = animates && !appears && view.bounds().size != CGSize::ZERO;
        let followed = content.filter(|_| moves).map(|(_, resize, size)| {
            let run = self.follow_runs.get().wrapping_add(1);
            self.follow_runs.set(run);
            (resize, size, run)
        });
        if followed.is_none() && !s.decor.following() {
            return None;
        }
        s.decor.follow(
            followed.map(|(resize, ..)| resize),
            followed.map_or(0, |(.., run)| run),
        );
        s.decor.scale_content(view, None, None);
        self.decorate(id);
        followed
    }

    /// The frame animation of shared element `id` that `run` of its
    /// content following it ([`Decor::follow`]) went with ended: unless a
    /// later frame took over, its children go back to its own `overflow`
    /// and size.
    pub(crate) fn content_followed(&mut self, id: NodeId, run: u64) {
        let Some(s) = self.views.get_mut(id as usize) else {
            return;
        };
        if !s.decor.follow_ended(run) {
            return;
        }
        s.decor.scale_content(s.native.view(), None, None);
        self.decorate(id);
    }

    /// Fades or shrinks view `id` out where it is, then removes it
    /// ([`Mounter::disappeared`]) unless it came back.
    fn disappear(
        &mut self,
        id: NodeId,
        t: &LayoutTransition,
        previews: Option<&crate::system_context_menu::ActivePreviews>,
    ) {
        let Some(s) = self.slot(id) else { return };
        let view = s.native.view().retain();
        let run = self.leaving_run + 1;
        let (target, property) = (view.clone(), t.property);
        let events = self.target.clone();
        let t = if property == LayoutProperty::Scale {
            without_overshoot(*t)
        } else {
            *t
        };
        let run_ms = animate(
            &t,
            &self.keyboard_motion,
            &view,
            self.mtm,
            move || match property {
                LayoutProperty::Opacity => target.setAlpha(0.0),
                LayoutProperty::Scale => target
                    .layer()
                    .setTransform(scaled_transform(&target.layer().transform(), 0.01)),
            },
            Some(Rc::new(move || {
                events.with_mounter(move |m| m.disappeared(run))
            })),
        );
        if let Some(previews) = previews
            && let Some(settle) =
                crate::system_context_menu::animation_settle_delay(t.delay_ms, run_ms as f32)
        {
            previews.mark_view_settled_after(&view, settle);
        }
        self.leaving_run = run;
        self.leaving.push(Leaving {
            id,
            view,
            run,
            modal: None,
            deleted: Vec::new(),
            page: None,
        });
    }

    /// Keeps what `items` delete in the pages they take out of a stack while
    /// these show: UIKit moves such a page out only once the batch is
    /// applied, and it would go empty. Before the batch, as Rust deletes
    /// what is in a page before the page.
    fn keep_leaving_pages(&mut self, items: &[MountItem]) {
        if self.hosts.is_empty() {
            return;
        }
        let removed = |item: &MountItem| match *item {
            MountItem::Remove { id } | MountItem::Delete { id } => Some(id),
            _ => None,
        };
        let mut pages: Vec<Leaving> = Vec::new();
        for id in items.iter().filter_map(removed) {
            let Some(&stack) = self.hosts.get(&id) else {
                continue;
            };
            let Some(Slot {
                native: Native::Screen(screen),
                ..
            }) = self.slot(id)
            else {
                continue;
            };
            // Off screen, or a page of a stack that goes as a whole: it goes
            // with what is around it.
            if screen.view.window().is_none()
                || pages.iter().any(|p| p.id == id)
                || items.iter().filter_map(removed).any(|id| id == stack)
                || self.leaving_around(&screen.view).is_some()
            {
                continue;
            }
            if let Some((key, nav)) = self.shown_in(stack) {
                pages.extend(self.leaving_page(id, key, nav));
            }
        }
        self.leaving.append(&mut pages);
    }

    /// Page `id`, for what is deleted in it to stay ([`LeavingPage`]).
    fn leaving_page(
        &self,
        id: NodeId,
        key: NodeId,
        nav: Retained<crate::navigation::NavController>,
    ) -> Option<Leaving> {
        let items = (self.hosts.iter())
            .filter(|&(_, &host)| host == id)
            .filter_map(|(&item, _)| match &self.slot(item)?.native {
                Native::HeaderItem(view) => Some(Retained::into_super(view.clone())),
                _ => None,
            })
            .collect();
        Some(Leaving {
            id,
            view: self.slot(id)?.native.view().retain(),
            run: 0,
            modal: None,
            deleted: Vec::new(),
            page: Some(LeavingPage {
                key,
                nav,
                items,
                waits: false,
            }),
        })
    }

    /// Lets go of the removed pages that UIKit has moved out, with what was
    /// deleted in them. The others wait: for the transition that moves them,
    /// or for the one before it to end.
    fn settle_pages(&mut self) {
        let mut i = 0;
        while let Some(leaving) = self.leaving.get_mut(i) {
            let Some(page) = &mut leaving.page else {
                i += 1;
                continue;
            };
            let coordinator = page.nav.transitionCoordinator();
            let moves = leaving.view.window().is_some()
                && (coordinator.is_some() || self.deferred_stacks.contains(&page.key));
            if !moves {
                let gone = self.leaving.swap_remove(i);
                self.drop_deleted(gone.deleted);
                continue;
            }
            i += 1;
            // A change put off comes back here once it is made.
            let Some(coordinator) = coordinator.filter(|_| !page.waits) else {
                continue;
            };
            page.waits = true;
            let (shared, id) = (self.shared.clone(), leaving.id);
            let done = RcBlock::new(
                move |_: NonNull<
                    ProtocolObject<dyn UIViewControllerTransitionCoordinatorContext>,
                >| { Self::page_moved(&shared, id) },
            );
            // Refused when the transition is already ending.
            if !coordinator.animateAlongsideTransition_completion(None, Some(&done)) {
                Self::page_moved(&self.shared, id);
            }
        }
    }

    /// A transition of the stack that removed page `id` ended: settles it on
    /// the next main-queue turn, as [`Mounter::finish_deferred`].
    fn page_moved(shared: &SharedMounter, id: NodeId) {
        let shared = shared.clone();
        DispatchQueue::main().exec_async(move || {
            let mtm = MainThreadMarker::new().expect("main queue");
            if let Some(m) = shared.get(mtm).borrow_mut().as_mut() {
                for l in m.leaving.iter_mut().filter(|l| l.id == id) {
                    if let Some(page) = &mut l.page {
                        page.waits = false;
                    }
                }
                m.settle_pages();
            }
        });
    }

    /// Keeps the content of the modals `items` delete while they show, until
    /// UIKit's motion took them off the screen: JS releases a modal the app
    /// closes at once, with all in it, and an empty sheet would slide down.
    /// Before any item applies: what is in a modal may be deleted first.
    fn keep_leaving_modals(&mut self, items: &[MountItem]) {
        for item in items {
            let MountItem::Delete { id } = *item else {
                continue;
            };
            if !self.modal_attached.iter().any(|&(m, _)| m == id) {
                continue;
            }
            let Some(modal) = self.modal(id) else {
                continue;
            };
            if modal.config.animation == nsh_core::ModalAnimation::None || modal.gone() {
                continue;
            }
            let controller = modal.controller.clone();
            let view = Retained::into_super(modal.view.clone());
            // One the app dismisses, or that goes with one under it, ends
            // with that dismissal ([`Mounter::present_waiting`]).
            let shared = self.shared.clone();
            controller.when_closed_natively(move || Self::present_waiting(&shared));
            self.leaving_run += 1;
            self.leaving.push(Leaving {
                id,
                view,
                run: self.leaving_run,
                modal: Some(controller),
                deleted: Vec::new(),
                page: None,
            });
        }
    }

    /// Takes down the content kept for modals that are gone by now
    /// ([`Mounter::keep_leaving_modals`]).
    fn drop_gone_modals(&mut self) {
        let gone: Vec<u64> = (self.leaving.iter())
            .filter(|l| (l.modal.as_ref()).is_some_and(|c| c.presentingViewController().is_none()))
            .map(|l| l.run)
            .collect();
        for run in gone {
            self.disappeared(run);
        }
    }

    /// The removal animation `run` finished.
    pub(crate) fn disappeared(&mut self, run: u64) {
        let Some(i) = self.leaving.iter().position(|l| l.run == run) else {
            return;
        };
        let gone = self.leaving.swap_remove(i);
        let previews = crate::system_context_menu::active_previews();
        if let Some(previews) = previews.as_ref() {
            previews.mark_view_removed(&gone.view);
        }
        gone.view.removeFromSuperview();
        if let Some(previews) = previews.as_ref() {
            previews.flush();
        }
        // A list may have made its cell again under the same id.
        if let Some(s) = self.views.get_mut(gone.id as usize)
            && std::ptr::eq(&*gone.view, s.native.view())
        {
            // The app may put it back.
            let view = s.native.view();
            view.layer().removeAllAnimations();
            crate::native_view::sync_scroll_mask(view);
            apply_dynamic(s, &self.animator, true);
        }
        self.drop_deleted(gone.deleted);
    }

    /// The innermost removal that animates `view` out, itself or with a view
    /// around it (a page's header items are in the bar, not in the page).
    fn leaving_around(&self, view: &UIView) -> Option<usize> {
        if self.leaving.is_empty() {
            return None;
        }
        let mut around = Some(view.retain());
        while let Some(v) = around {
            let at = self.leaving.iter().position(|l| {
                l.view == v || (l.page.as_ref()).is_some_and(|page| page.items.contains(&v))
            });
            if at.is_some() {
                return at;
            }
            around = v.superview();
        }
        None
    }

    /// Takes down the nodes deleted in a view that animated out.
    fn drop_deleted(&mut self, deleted: Vec<(NodeId, Box<Slot>)>) {
        for (id, slot) in deleted {
            slot.native.view().removeFromSuperview();
            self.shaders.remove(id);
            self.gpu.deleted(id);
        }
    }

    fn set_refreshing(&mut self, id: NodeId, on: bool) {
        let mtm = self.mtm;
        let target = self.target.clone();
        let Some(s) = self.slot_mut(id) else { return };
        let Native::Scroll(scroll) = &s.native else {
            return;
        };
        let room = refresh_inset(s).0 as CGFloat;
        let own = s
            .behavior
            .as_ref()
            .is_some_and(|b| b.refresh_indicator.is_some());
        match &mut s.gestures.refresh {
            Some(Refresh::Native(control)) if control.isRefreshing() != on => {
                if on {
                    control.beginRefreshing();
                } else {
                    control.endRefreshing();
                }
            }
            Some(Refresh::Custom {
                spinner,
                refreshing,
            }) if *refreshing != on => {
                *refreshing = on;
                let mut inset = scroll.contentInset();
                let base = s
                    .behavior
                    .as_ref()
                    .map_or(0.0, |b| b.content_inset.top.0 as CGFloat);
                // The app's indicator is revealed below what UIKit adds; the
                // Mac idiom's spinner where it always was.
                let lead = if own { rest_top(scroll, base) } else { 0.0 };
                inset.top = base + if on { room } else { 0.0 };
                if on {
                    if let Some(spinner) = spinner {
                        spinner.startAnimating();
                    }
                    target.with_discrete_scroll(|| scroll.setContentInset(inset));
                    // Reveal the spinner if the list rests at its top. On the
                    // next turn: a release past the top has already started
                    // its bounce towards the old inset, which this replaces.
                    let scroll = MainThreadBound::new(scroll.clone(), mtm);
                    DispatchQueue::main().exec_async(move || {
                        let mtm = MainThreadMarker::new().expect("main queue");
                        let scroll = scroll.get(mtm);
                        let offset = scroll.contentOffset();
                        if offset.y <= -lead && !scroll.isDragging() {
                            scroll.setContentOffset_animated(
                                CGPoint::new(offset.x, -(lead + room)),
                                true,
                            );
                        }
                    });
                } else {
                    if let Some(spinner) = spinner {
                        spinner.stopAnimating();
                    }
                    let scroll = scroll.clone();
                    let block = block2::RcBlock::new(move || scroll.setContentInset(inset));
                    UIView::animateWithDuration_animations(0.25, &block, mtm);
                }
            }
            _ => {}
        }
    }

    /// The user released a drag: a far enough pull past the top starts a
    /// custom refresh (the app's indicator measures it from where the
    /// content rests).
    pub(crate) fn drag_ended(&mut self, id: NodeId, offset: CGPoint) {
        let Some(s) = self.slot(id) else { return };
        let Native::Scroll(scroll) = &s.native else {
            return;
        };
        let behavior = s.behavior.as_deref().cloned().unwrap_or_default();
        let pulled = if behavior.refresh_indicator.is_some() {
            offset.y + rest_top(scroll, behavior.content_inset.top.0 as CGFloat)
        } else {
            offset.y
        };
        if let Some(Refresh::Custom {
            refreshing: false, ..
        }) = s.gestures.refresh
            && behavior.refreshes(Points(pulled as f32))
        {
            self.set_refreshing(id, true);
            self.control
                .dispatch_event(id, EventKind::Refresh, EventPayload::None);
        }
    }

    /// UIKit's refresh control `control`, made for scroll view `id`, was
    /// pulled. Only the control that scroll view holds now refreshes it: one
    /// left over from a deleted view (whose id a new view may take) or
    /// replaced by another indicator reports nothing.
    pub(crate) fn refresh_pulled(&self, id: NodeId, control: &UIRefreshControl) {
        let held = self.slot(id).and_then(|s| s.gestures.refresh.as_ref());
        if holds_refresh(held, control) {
            self.control
                .dispatch_event(id, EventKind::Refresh, EventPayload::None);
        }
    }

    /// Brings a list's sticky cells above its other cells (the cells of a
    /// list in the scroll view's viewport are in that list, where the core
    /// keeps them on top).
    fn front_sticky(&self, list: NodeId) {
        let (Some(cells), Some(l)) = (self.sticky.get(&list), self.slot(list)) else {
            return;
        };
        let container = l.native.view();
        // A fading view's cells are in its holder, its bars beside it.
        let holder = crate::native_view::fade_holder(container);
        for c in cells {
            if let Some(s) = self.slot(c.cell)
                && let Some(parent) = s.native.view().superview()
                && (&*parent == container || holder.as_deref() == Some(&*parent))
            {
                parent.bringSubviewToFront(s.native.view());
            }
        }
    }

    /// Gives scroll view `id` the fading edges of its behavior, along its
    /// axis, its built-in bars left out of them (`crate::native_view::set_fade`).
    fn sync_fade(&self, id: NodeId) {
        let Some(s) = self.slot(id) else { return };
        let Native::Scroll(_) = &s.native else { return };
        let view = s.native.view();
        let edge = s
            .behavior
            .as_ref()
            .map(|b| b.fading_edge)
            .unwrap_or_default();
        if edge.is_none() && !crate::native_view::fades(view) {
            return;
        }
        let pinned: Vec<Retained<UIView>> = (self.sticky.get(&id).into_iter().flatten())
            .filter(|c| c.pinned)
            .filter_map(|c| self.slot(c.cell))
            .map(|c| c.native.view().retain())
            .collect();
        let zoom = s.zoom_view();
        crate::native_view::set_fade(
            view,
            edge,
            s.horizontal,
            s.mirrored,
            zoom.as_deref(),
            s.decor.container(view),
            &pinned,
            self.mtm,
        );
    }

    /// Moves a list's sticky cells with its scroll offset: each one stays
    /// at the top of the viewport until the next pushes it out.
    fn pin_sticky(&mut self, list: NodeId) {
        let (horizontal, at) = {
            let Some(l) = self.views.get(list as usize) else {
                return;
            };
            let Native::Scroll(scroll) = &l.native else {
                return;
            };
            (l.horizontal, scroll.contentOffset())
        };
        let origin = nsh_core::geometry::point(Points(at.x as f32), Points(at.y as f32));
        let Some(cells) = self.sticky.get(&list) else {
            return;
        };
        for c in cells {
            let Some(s) = self.views.get_mut(c.cell as usize) else {
                continue;
            };
            // An animated offset is the graph's (pinned again with its frames).
            let extra = c.offset.map_or(0.0, |n| self.animator.value(n));
            let shift = c.shift(origin, horizontal, Points(extra));
            let shift = (shift.x.0, shift.y.0);
            if s.sticky_shift != shift {
                s.sticky_shift = shift;
                write_dynamic_transform(s, &self.animator);
            }
        }
    }

    /// A scroll view moved: feeds its scroll value in the same frame.
    /// Scroll view `id` zoomed: centers its content again (`centerContent`).
    pub(crate) fn zoomed(&mut self, id: NodeId) {
        if let Some(
            s @ Slot {
                native: Native::Scroll(scroll),
                ..
            },
        ) = self.slot(id)
            && s.centers()
            && let Some(zoom) = s.zoom_view()
        {
            crate::zoom::layout(scroll, &zoom, zoom.bounds().size, true);
        }
    }

    pub(crate) fn scrolled(&mut self, id: NodeId, offset: CGPoint, discrete: bool) {
        self.spare_web.scrolled();
        let start = self.fps.is_some().then(Instant::now);
        self.follow_scroll(id, offset, discrete);
        if let (Some(fps), Some(start)) = (&self.fps, start) {
            fps.scrolled(start.elapsed());
        }
    }

    fn follow_scroll(&mut self, id: NodeId, offset: CGPoint, discrete: bool) {
        self.pin_sticky(id);
        // Shader and GPU views scrolled back into sight render what fell
        // due.
        self.shaders.scrolled();
        self.gpu.reveal();
        if self.shaders.pictured()
            && let Some(s) = self.views.get(id as usize)
        {
            self.shaders.ui_changed(s.native.view());
        }
        for (_, area) in &self.areas {
            area.scrolled();
        }
        let Some(s) = self.slot(id) else { return };
        let mut fed = false;
        if let Some(node) = s.scroll_value {
            let value = if s.horizontal { offset.x } else { offset.y };
            self.animator.set(node, value as f32);
            fed = true;
        }
        if let Some(s) = self.slot_mut(id)
            && let Some(node) = s.pull_value
            && let Native::Scroll(scroll) = &s.native
        {
            let base = s
                .behavior
                .as_ref()
                .map_or(0.0, |b| b.content_inset.top.0 as CGFloat);
            let pull = (-offset.y - rest_top(scroll, base)).max(0.0);
            if pull != s.pull {
                s.pull = pull;
                self.animator.set(node, pull as f32);
                fed = true;
            }
        }
        let mut preview_anim_updated = false;
        let mut finished_flushed = false;
        if fed {
            let source = if discrete {
                AnimSource::Batch
            } else {
                AnimSource::Gesture
            };
            preview_anim_updated = self.apply_animations(source);
            finished_flushed = self.report_finished();
        }
        if discrete {
            if let Some(previews) = crate::system_context_menu::active_previews() {
                if let Some(s) = self.slot(id) {
                    previews.mark_view_dirty(s.native.view());
                }
                if !finished_flushed
                    && (preview_anim_updated
                        || (!self.preview_anim_nodes.is_empty()
                            && self.animator.drivers_epoch() != self.preview_drivers_epoch))
                {
                    self.flush_settled_preview_anim_nodes_with(&previews, false);
                }
                previews.flush();
            } else {
                self.clear_preview_anim_tracking();
            }
        }
    }

    /// Scroll view `id` came to rest (`onScrollEnd`).
    pub(crate) fn scroll_ended(&mut self, id: NodeId) {
        if let Some(node) = self.slot(id).and_then(|s| s.scroll_value) {
            self.animator.settle(node);
        }
        // Zoomed in, it may show images it did not when the zoom ended.
        if let Some(zoom) = self.slot(id).and_then(Slot::zoom_view)
            && crate::zoom::zoomed_in(&zoom)
        {
            self.sharpen_zoomed_images(&zoom);
        }
        if let Some(previews) = crate::system_context_menu::active_previews() {
            if let Some(s) = self.slot(id) {
                previews.mark_view_dirty(s.native.view());
            }
            self.flush_preview_gesture_nodes_with(&previews);
            previews.flush();
        } else {
            self.clear_preview_anim_tracking();
        }
    }

    /// Display link frame.
    pub(crate) fn tick(&mut self) {
        let start = self.fps.is_some().then(Instant::now);
        let changed = self.animator.tick();
        if changed {
            self.apply_animations(AnimSource::Tick);
        }
        self.report_finished();
        self.check_preview_anim_epoch();
        if let (Some(fps), Some(start)) = (&self.fps, start) {
            fps.ticked(start.elapsed(), changed);
        }
    }

    /// Lays the stacks inside [`Mounter::untransformed`] out again.
    ///
    /// UIKit lays a stack out through the transforms around it: a header
    /// that changes while a container shows the stack moved or scaled (a
    /// push drawer) gets its bar laid out for that picture, which puts a bar
    /// the device keeps along one side of the screen (the iPhone Duo's
    /// vertical bar) on the side the picture is nearest. A transform going
    /// back to the identity starts no layout pass, so the bar would stay
    /// there, and the stack's safe area with what it was measured through
    /// the transform, until something else lays it out. The scroll
    /// indicators of its pages are left behind too ([`replace_indicators`]).
    fn lay_out_untransformed(&mut self) {
        if self.untransformed.is_empty() {
            return;
        }
        let views: Vec<Retained<UIView>> = std::mem::take(&mut self.untransformed)
            .into_iter()
            .filter_map(|id| self.slot(id).map(|s| s.native.view().retain()))
            .collect();
        let inside = |nav: &UINavigationController| {
            nav.viewIfLoaded()
                .is_some_and(|v| views.iter().any(|t| v.isDescendantOfView(t)))
        };
        let mut stacks = Vec::new();
        for (_, slot) in self.views.iter() {
            if let Native::Stack(stack) = &slot.native
                && inside(&stack.nav)
            {
                crate::navigation::lay_out_in_place(&stack.nav);
                stacks.extend(stack.nav.viewIfLoaded());
            }
        }
        // A collapsed split's pages are in its compact stack.
        for split in self.splits.values() {
            if inside(&split.compact.nav) {
                crate::navigation::lay_out_in_place(&split.compact.nav);
                stacks.extend(split.compact.nav.viewIfLoaded());
            }
        }
        if stacks.is_empty() {
            return;
        }
        for (_, slot) in self.views.iter() {
            if let Native::Scroll(scroll) = &slot.native
                && stacks.iter().any(|stack| scroll.isDescendantOfView(stack))
            {
                replace_indicators(scroll);
            }
        }
    }

    fn unlink_anim_view_nodes(
        &mut self,
        id: NodeId,
        old: &[(AnimationProp, nsh_core::animation::NodeId)],
    ) {
        for &(_, node) in old {
            if let Some(views) = self.anim_node_views.get_mut(&node) {
                if let Some(pos) = views.iter().position(|&v| v == id) {
                    views.swap_remove(pos);
                }
                if views.is_empty() {
                    self.anim_node_views.remove(&node);
                }
            }
        }
    }

    fn unlink_sticky_anim_nodes(&mut self, list: NodeId, cells: &[StickyCell]) {
        for cell in cells {
            if let Some(node) = cell.offset
                && let Some(lists) = self.sticky_node_lists.get_mut(&node)
            {
                if let Some(pos) = lists.iter().position(|&l| l == list) {
                    lists.swap_remove(pos);
                }
                if lists.is_empty() {
                    self.sticky_node_lists.remove(&node);
                }
            }
        }
    }

    fn link_sticky_anim_nodes(&mut self, list: NodeId, cells: &[StickyCell]) {
        for cell in cells {
            if let Some(node) = cell.offset {
                let lists = self.sticky_node_lists.entry(node).or_default();
                if !lists.contains(&list) {
                    lists.push(list);
                }
            }
        }
    }

    fn sync_dirty_animations(&mut self) {
        self.anim_scratch_nodes.clear();
        self.animator.drain_dirty(&mut self.anim_scratch_nodes);
        for &node in &self.anim_scratch_nodes {
            if let Some(views) = self.anim_node_views.get(&node) {
                self.dirty_animated.extend(views.iter().copied());
            }
            if let Some(lists) = self.sticky_node_lists.get(&node) {
                self.dirty_sticky_anim.extend(lists.iter().copied());
            }
        }
    }

    fn clear_preview_anim_tracking(&mut self) {
        if self.preview_anim_nodes.is_empty() && self.preview_gesture_nodes.is_empty() {
            return;
        }
        self.preview_anim_nodes.clear();
        self.preview_gesture_nodes.clear();
        self.preview_changed_views.clear();
    }

    fn forget_preview_anim_view(&mut self, id: NodeId) {
        if self.preview_anim_nodes.is_empty() && self.preview_gesture_nodes.is_empty() {
            return;
        }
        self.preview_anim_nodes.remove(&id);
        self.preview_gesture_nodes.remove(&id);
    }

    fn apply_animations(&mut self, source: AnimSource) -> bool {
        self.sync_dirty_animations();
        if self.dirty_animated.is_empty() && self.dirty_sticky_anim.is_empty() {
            self.anim_scratch_nodes.clear();
            return false;
        }
        let pictured = self.shaders.pictured();
        let previews = crate::system_context_menu::active_previews();
        let backdrop_id = self.animated_backdrop.map(|(id, _)| id);
        let mut backdrop_dirty = false;
        self.anim_scratch_views.clear();
        self.anim_scratch_views.extend(self.dirty_animated.drain());
        self.preview_changed_views.clear();
        for &id in &self.anim_scratch_views {
            if Some(id) == backdrop_id {
                backdrop_dirty = true;
            }
            let Some(s) = self.views.get_mut(id as usize) else {
                continue;
            };
            let (mut changed, untransformed) = apply_dynamic(s, &self.animator, false);
            if untransformed {
                self.untransformed.push(id);
            }
            // Shaders get their bound uniforms when any slot changed.
            if self.shaders.has(id) && update_shader_args(s, &self.animator) {
                self.shaders
                    .set_args(id, s.applied.shader_args.iter().copied());
                changed = true;
            }
            // A component's or a GPU view's own prop is left out: shaders do
            // not take their pictures again for it.
            if changed && pictured {
                self.shaders.ui_changed(s.native.view());
            }
            // GPU views' renderers get their bound props' changes.
            changed |= self.gpu.animated(id, &s.bindings, &self.animator);
            // Components get their bound props' changes (no view borrowed while
            // they run but their own slot).
            if let Native::Component(host) = &mut s.native {
                changed |= host.push(&s.bindings, &self.animator);
            }
            if changed && let Some(previews) = previews.as_ref() {
                let already_tracked = self.preview_anim_nodes.contains_key(&id)
                    || self.preview_gesture_nodes.contains_key(&id);
                if already_tracked || previews.contains_view(s.native.view()) {
                    self.preview_changed_views.insert(id);
                }
            }
        }
        let mut preview_anim_updated = false;
        if !self.preview_changed_views.is_empty() {
            let is_gesture = source == AnimSource::Gesture;
            for &node in &self.anim_scratch_nodes {
                if let Some(views) = self.anim_node_views.get(&node) {
                    for &id in views {
                        if self.preview_changed_views.contains(&id) {
                            if is_gesture {
                                self.preview_gesture_nodes
                                    .entry(id)
                                    .or_default()
                                    .insert(node);
                            } else {
                                self.preview_anim_nodes.entry(id).or_default().insert(node);
                                if let Some(nodes) = self.preview_gesture_nodes.get_mut(&id) {
                                    nodes.remove(&node);
                                    if nodes.is_empty() {
                                        self.preview_gesture_nodes.remove(&id);
                                    }
                                }
                                preview_anim_updated = true;
                            }
                        }
                    }
                }
            }
            self.preview_changed_views.clear();
        }
        self.anim_scratch_views.clear();
        self.anim_scratch_nodes.clear();
        // Sticky cells whose animated offset changed follow it.
        if !self.dirty_sticky_anim.is_empty() {
            self.anim_scratch_views
                .extend(self.dirty_sticky_anim.drain());
            for i in 0..self.anim_scratch_views.len() {
                self.pin_sticky(self.anim_scratch_views[i]);
            }
            self.anim_scratch_views.clear();
        }
        self.lay_out_untransformed();
        self.shaders.moved();
        if backdrop_dirty && let Some((id, previous)) = self.animated_backdrop {
            self.follow_animated_background(id, previous);
        }
        preview_anim_updated
    }

    fn check_preview_anim_epoch(&mut self) {
        // Runs on every display link frame, nearly always with no preview up.
        if self.preview_anim_nodes.is_empty() && self.preview_gesture_nodes.is_empty() {
            return;
        }
        if !crate::system_context_menu::has_active_preview() {
            self.clear_preview_anim_tracking();
            return;
        }
        if !self.preview_anim_nodes.is_empty()
            && self.animator.drivers_epoch() != self.preview_drivers_epoch
        {
            self.flush_settled_preview_anim_nodes(true);
        }
    }

    fn flush_settled_preview_anim_nodes(&mut self, schedule_now: bool) {
        self.preview_drivers_epoch = self.animator.drivers_epoch();
        if self.preview_anim_nodes.is_empty() {
            return;
        }
        let Some(previews) = crate::system_context_menu::active_previews() else {
            self.clear_preview_anim_tracking();
            return;
        };
        self.flush_settled_preview_anim_nodes_with(&previews, schedule_now);
    }

    fn flush_settled_preview_anim_nodes_with(
        &mut self,
        previews: &crate::system_context_menu::ActivePreviews,
        schedule_now: bool,
    ) {
        self.preview_drivers_epoch = self.animator.drivers_epoch();
        if self.preview_anim_nodes.is_empty() {
            return;
        }
        let candidates: rustc_hash::FxHashSet<_> = self
            .preview_anim_nodes
            .values()
            .flat_map(|nodes| nodes.iter().copied())
            .collect();
        let mut active = rustc_hash::FxHashSet::default();
        self.animator.collect_animating_nodes(
            &candidates,
            &mut active,
            &mut self.preview_anim_scratch,
        );
        let mut settled_views = Vec::new();
        self.preview_anim_nodes.retain(|&view_id, nodes| {
            let before = nodes.len();
            nodes.retain(|node| active.contains(node));
            if nodes.len() < before {
                settled_views.push(view_id);
            }
            !nodes.is_empty()
        });
        for view_id in settled_views {
            if let Some(s) = self.views.get(view_id as usize) {
                previews.mark_view_dirty(s.native.view());
            }
        }
        if schedule_now {
            previews.flush();
        }
    }

    pub(crate) fn flush_preview_gesture_nodes(&mut self) {
        if self.preview_gesture_nodes.is_empty() {
            return;
        }
        let Some(previews) = crate::system_context_menu::active_previews() else {
            self.clear_preview_anim_tracking();
            return;
        };
        self.flush_preview_gesture_nodes_with(&previews);
        previews.flush();
    }

    fn flush_preview_gesture_nodes_with(
        &mut self,
        previews: &crate::system_context_menu::ActivePreviews,
    ) {
        if self.preview_gesture_nodes.is_empty() {
            return;
        }
        let drained = std::mem::take(&mut self.preview_gesture_nodes);
        let candidates: rustc_hash::FxHashSet<_> = drained
            .values()
            .flat_map(|nodes| nodes.iter().copied())
            .collect();
        let mut active = rustc_hash::FxHashSet::default();
        self.animator.collect_animating_nodes(
            &candidates,
            &mut active,
            &mut self.preview_anim_scratch,
        );
        let mut settled_views = Vec::new();
        let mut handed_off = false;
        for (view_id, nodes) in drained {
            let mut any_settled = false;
            for anim_node in nodes {
                if active.contains(&anim_node) {
                    self.preview_anim_nodes
                        .entry(view_id)
                        .or_default()
                        .insert(anim_node);
                    handed_off = true;
                } else {
                    any_settled = true;
                }
            }
            if any_settled {
                settled_views.push(view_id);
            }
        }
        if handed_off {
            self.preview_drivers_epoch = self.animator.drivers_epoch();
        }
        for view_id in settled_views {
            if let Some(s) = self.views.get(view_id as usize) {
                previews.mark_view_dirty(s.native.view());
            }
        }
    }

    fn report_finished(&mut self) -> bool {
        let finished = self.animator.take_finished();
        if !finished.is_empty() {
            self.flush_settled_preview_anim_nodes(true);
            self.control.animations_finished(finished);
            true
        } else {
            false
        }
    }
}

impl Drop for Mounter {
    fn drop(&mut self) {
        // The app stopped: the host's handles to its scroll views die.
        self.scrolls.clear(&self.scroll_watchers);
        if let Some(asked) = &self.asked {
            asked.app_stopped(self.mtm);
        }
        // Its application menu goes, as `setApplicationMenu(null)` does.
        crate::main_menu::set(&self.shared, None, self.mtm);
    }
}

/// The first scroll view in `view`'s subtree (breadth first).
pub(crate) fn first_scroll_view(view: &UIView) -> Option<Retained<UIScrollView>> {
    let mut queue = vec![view.retain()];
    while !queue.is_empty() {
        let mut next = Vec::new();
        for v in queue {
            for child in v.subviews().iter() {
                if let Ok(scroll) = child.clone().downcast::<UIScrollView>() {
                    return Some(scroll);
                }
                next.push(child);
            }
        }
        queue = next;
    }
    None
}

/// Has UIKit work out again how far the indicators of `scroll` keep from its
/// edges.
///
/// For a scroll view that fills a stack's page, UIKit takes that distance
/// from where the transforms around the stack show it, and keeps it: while a
/// push drawer has the stack aside, the part past the window's edge counts
/// as covered, by as much as the stack was moved (`safeAreaInsets` stays as
/// it was). The next change of traits, such as those for the app switcher's
/// pictures, puts the indicators there. The transform going back does not
/// take it away, nor does a layout pass or scrolling: a change of the
/// indicators' own insets does.
fn replace_indicators(scroll: &UIScrollView) {
    let nudged = |mut insets: objc2_ui_kit::UIEdgeInsets| {
        insets.right += 1.0;
        insets.bottom += 1.0;
        insets
    };
    let vertical = scroll.verticalScrollIndicatorInsets();
    scroll.setVerticalScrollIndicatorInsets(nudged(vertical));
    scroll.setVerticalScrollIndicatorInsets(vertical);
    let horizontal = scroll.horizontalScrollIndicatorInsets();
    scroll.setHorizontalScrollIndicatorInsets(nudged(horizontal));
    scroll.setHorizontalScrollIndicatorInsets(horizontal);
}

/// Adds or removes a gesture recognizer.
/// A view's own pan, as its `panActivation` asks: an edge pan is the
/// system's screen edge pan (which waits for a stack's swipe back, see
/// `gestureRecognizer:shouldRequireFailureOfGestureRecognizer:`); a pan
/// along a way or past offsets begins as the activation activates.
fn new_pan(
    mtm: MainThreadMarker,
    target: &Retained<EventTarget>,
    activation: Option<nsh_core::PanActivation>,
    handoff: bool,
) -> Retained<UIPanGestureRecognizer> {
    use nsh_core::PanEdge;
    use objc2_ui_kit::{UIRectEdge, UIScreenEdgePanGestureRecognizer};
    let action = sel!(handlePan:);
    let r: Retained<UIPanGestureRecognizer> = match activation {
        Some(nsh_core::PanActivation {
            edge: Some(edge), ..
        }) => {
            // SAFETY: `EventTarget` implements `handlePan:` and outlives
            // the recognizer (the mounter keeps both).
            let r = unsafe {
                UIScreenEdgePanGestureRecognizer::initWithTarget_action(
                    UIScreenEdgePanGestureRecognizer::alloc(mtm),
                    Some(target),
                    Some(action),
                )
            };
            r.setEdges(match edge {
                PanEdge::Left => UIRectEdge::Left,
                PanEdge::Right => UIRectEdge::Right,
                PanEdge::Top => UIRectEdge::Top,
                PanEdge::Bottom => UIRectEdge::Bottom,
                // An edge this backend does not know starts no pan.
                _ => UIRectEdge::None,
            });
            Retained::into_super(r)
        }
        Some(a) => Retained::into_super(crate::touch::ActivatedPan::new(mtm, a, target, action)),
        // SAFETY: as above.
        None => unsafe {
            UIPanGestureRecognizer::initWithTarget_action(
                UIPanGestureRecognizer::alloc(mtm),
                Some(target),
                Some(action),
            )
        },
    };
    r.setDelegate(Some(ProtocolObject::from_ref(&**target)));
    if handoff {
        r.setMaximumNumberOfTouches(1);
    }
    r
}

/// Adds or removes the gate of a view's `panActivation` (`PanGate`), which
/// decides with `activation` (`nsh_core::input::gate_activation`): none
/// while neither the view's native pan nor its responder follows the
/// activation, so that a view whose pan is off leaves the drags to its
/// content, among them a stack's swipe back from the middle of its page,
/// which the gate would otherwise prevent.
fn sync_gate(
    gate: &mut Option<Retained<crate::touch::PanGate>>,
    view: &UIView,
    activation: Option<nsh_core::PanActivation>,
    mtm: MainThreadMarker,
) {
    toggle(gate, activation.is_some(), view, || {
        crate::touch::PanGate::new(mtm, activation.unwrap_or_default())
    });
    if let (Some(gate), Some(a)) = (gate.as_ref(), activation) {
        gate.set_activation(a);
    }
}

fn toggle<G: AsRef<UIGestureRecognizer>>(
    slot: &mut Option<Retained<G>>,
    wanted: bool,
    view: &UIView,
    make: impl FnOnce() -> Retained<G>,
) {
    match (slot.as_ref(), wanted) {
        (None, true) => {
            let recognizer = make();
            view.addGestureRecognizer((*recognizer).as_ref());
            *slot = Some(recognizer);
        }
        (Some(recognizer), false) => {
            view.removeGestureRecognizer((**recognizer).as_ref());
            *slot = None;
        }
        _ => {}
    }
}

/// The modifier keys of UIKeyModifierFlags.
fn key_modifiers(flags: isize) -> nsh_core::keymap::Modifiers {
    // UIKeyModifierShift, Control, Alternate, Command.
    let has = |bit: u32| flags & (1 << bit) != 0;
    nsh_core::keymap::Modifiers {
        ctrl: has(18),
        alt: has(19),
        shift: has(17),
        cmd: has(20),
        alt_graph: false,
    }
}

fn viewport_size(size: CGSize) -> Size<Points> {
    Size::new(Points(size.width as f32), Points(size.height as f32))
}

/// The backdrop color and whether a finite native animation temporarily blocks it.
fn backdrop_color(slot: &Slot, viewport: CGSize, animator: &Animator) -> (Option<Color>, bool) {
    let view = slot.native.view();
    if !slot.style.radii().is_zero()
        || slot.style.clip_path().is_some()
        || slot
            .style
            .effects
            .as_ref()
            .is_some_and(|e| !e.mask_images.is_empty())
        || slot.style.animation.is_some()
        || view.isHidden()
        || view.alpha() != 1.0
    {
        return (None, false);
    }
    let layer = view.layer();
    if !layer.transform().is_identity() {
        return (None, false);
    }
    let color = opaque_backdrop(view.frame(), viewport, dynamic_background(slot, animator));
    match color.and_then(|_| coverage_animation(&layer)) {
        Some(CoverageAnimation::Finite) => (None, true),
        Some(CoverageAnimation::Persistent) => (None, false),
        None => (color, false),
    }
}

fn opaque_backdrop(frame: CGRect, viewport: CGSize, color: Color) -> Option<Color> {
    let (width, height) = (viewport.width, viewport.height);
    (color.0 & 0xff == 0xff
        && width > 0.0
        && height > 0.0
        && frame.origin.x <= 0.0
        && frame.origin.y <= 0.0
        && frame.origin.x + frame.size.width >= width
        && frame.origin.y + frame.size.height >= height)
        .then_some(color)
}

/// The keys of the animations a view goes on with from another's
/// ([`Carried::moves`]) start with this.
const CARRIED: &str = "nsh.carried.";

/// What a view starts a move with that goes on with another view's, itself
/// possibly (`MountItem::FrameFrom`).
struct Carried {
    /// How far its frame starts from its place: `x`, `y`, width, height.
    off: [f32; 4],
    /// The other view's moves, as moves of this one's center. UIKit adds
    /// what a new move goes to what the running ones still do, so with them
    /// the view goes on at the speed it has, as one moved twice does. A size
    /// starts at rest: the layers drawn at it move from where they start.
    moves: Vec<Retained<CABasicAnimation>>,
}

impl Carried {
    /// `None` when `view` does not move.
    fn of(view: &UIView, by: &nsh_core::FrameCarry) -> Option<Self> {
        let mut off = by.carry(shown_off(view)?);
        // A view in the other's content is where that one's size puts it.
        let moves = by
            .side
            .is_none()
            .then(|| center_moves(&view.layer(), by))
            .flatten();
        if moves.is_some() {
            // The moves have the center where it shows: only the size is off.
            off[0] = -off[2] / 2.0;
            off[1] = -off[3] / 2.0;
        }
        Some(Self {
            off,
            moves: moves.unwrap_or_default(),
        })
    }
}

/// The animations of `layer`'s frame, as `by` carries them over to the center
/// of another view. `None` when one is not of the kind UIKit makes: what is
/// left of the way, added to the place it goes to.
fn center_moves(
    layer: &CALayer,
    by: &nsh_core::FrameCarry,
) -> Option<Vec<Retained<CABasicAnimation>>> {
    let mut moves = Vec::new();
    for key in layer.animationKeys()?.iter() {
        // SAFETY: a key the layer just listed.
        let Some(a) = (unsafe { layer.animationForKey(&key) }) else {
            continue;
        };
        let Ok(a) = a.downcast::<CABasicAnimation>() else {
            continue;
        };
        let sized = match a.keyPath().map(|k| k.to_string()).as_deref() {
            Some("position") => false,
            Some("bounds.size") => true,
            Some("bounds" | "position.x" | "position.y") => return None,
            _ => continue,
        };
        if !a.isAdditive() {
            return None;
        }
        let center = |value: Option<Retained<AnyObject>>| {
            let value = value?;
            let [x, y] = pair(&value)?.map(|v| v as f32);
            // The center stays where it is as the size changes.
            let frame = if sized {
                [-x / 2.0, -y / 2.0, x, y]
            } else {
                [x, y, 0.0, 0.0]
            };
            let [x, y, width, height] = by.carry(frame);
            let at = CGPoint::new((x + width / 2.0) as CGFloat, (y + height / 2.0) as CGFloat);
            Some((at, NSValue::new(at)))
        };
        let ((from, from_value), (to, to_value)) = (center(a.fromValue())?, center(a.toValue())?);
        if from == CGPoint::ZERO && to == CGPoint::ZERO {
            continue;
        }
        // The timing with it, so far as it has run. UIKit counts the ends of
        // its own by their delegate, and a property animator takes them away
        // there: the copy goes by itself.
        let moved = a.copy();
        moved.setDelegate(None);
        moved.setRemovedOnCompletion(true);
        moved.setKeyPath(Some(ns_string!("position")));
        // SAFETY: a `position` takes points.
        unsafe {
            moved.setFromValue(Some(&from_value));
            moved.setToValue(Some(&to_value));
        }
        moves.push(moved);
    }
    Some(moves)
}

/// The two numbers of a point or a size an animation has as its value.
fn pair(value: &AnyObject) -> Option<[CGFloat; 2]> {
    let value = value.downcast_ref::<NSValue>()?;
    if value.contains_encoding::<CGPoint>() {
        // SAFETY: a `CGPoint`, as just checked.
        let at = unsafe { value.get::<CGPoint>() };
        Some([at.x, at.y])
    } else if value.contains_encoding::<CGSize>() {
        // SAFETY: a `CGSize`, as just checked.
        let size = unsafe { value.get::<CGSize>() };
        Some([size.width, size.height])
    } else {
        None
    }
}

/// How far `view` shows from where its frame's animation goes, as the core
/// has frames (without its transform): `x`, `y`, width, height. `None` when
/// it does not move.
fn shown_off(view: &UIView) -> Option<[f32; 4]> {
    let layer = view.layer();
    layer.animationKeys()?;
    // SAFETY: the presentation copy is only read.
    let shown = unsafe { layer.presentationLayer() }?;
    let ((at, size), (to, to_size)) = (
        (shown.position(), shown.bounds().size),
        (layer.position(), layer.bounds().size),
    );
    let (width, height) = (size.width - to_size.width, size.height - to_size.height);
    // The position is that of the center.
    Some(
        [
            at.x - to.x - width / 2.0,
            at.y - to.y - height / 2.0,
            width,
            height,
        ]
        .map(|v| v as f32),
    )
}

/// Ends the animations UIKit runs of `view`'s frame (`set_frame`).
fn end_frame_animations(view: &UIView) {
    let layer = view.layer();
    let Some(keys) = layer.animationKeys() else {
        return;
    };
    for key in keys.iter() {
        let name = key.to_string();
        if ["position", "bounds.size", CARRIED]
            .iter()
            .any(|k| name.starts_with(k))
        {
            layer.removeAnimationForKey(&key);
        }
    }
}

/// Sets a frame through `bounds` + `center`: `frame` is undefined for
/// transformed views, and a scroll view's bounds origin is its scroll
/// offset, which must be kept.
fn set_frame(view: &UIView, frame: Bounds<Points>) {
    let origin = view.bounds().origin;
    view.setBounds(CGRect::new(
        origin,
        CGSize::new(
            frame.size.width.0 as CGFloat,
            frame.size.height.0 as CGFloat,
        ),
    ));
    view.setCenter(CGPoint::new(
        (frame.origin.x.0 + frame.size.width.0 / 2.0) as CGFloat,
        (frame.origin.y.0 + frame.size.height.0 / 2.0) as CGFloat,
    ));
}

/// The size in pixels the image of `slot`, shown in `view`, decodes at: its
/// longer side (0: the image's own size, which `center` shows), and the box
/// `cover` and `fill` fill, where an image of another shape decodes past its
/// longer side.
fn image_pixels(slot: &Slot, view: &UIView, scale: CGFloat) -> (u32, Option<(u32, u32)>) {
    let size = view.bounds().size;
    let mode = slot.decor.resize_mode();
    let zoom = if slot.image.as_ref().is_some_and(crate::image::zooms_in) {
        crate::zoom::image_zoom(view).unwrap_or(1.0)
    } else {
        1.0
    };
    let pixels = |side| crate::image::display_pixels(side, scale, zoom);
    let max_pixels = if mode == ResizeMode::Center {
        0
    } else {
        pixels(size.width.max(size.height))
    };
    let cover = (crate::image::fills(mode) && max_pixels > 0)
        .then(|| (pixels(size.width), pixels(size.height)));
    (max_pixels, cover)
}

/// The opacity to show: the style's or its animated value.
fn dynamic_background(slot: &Slot, animator: &Animator) -> Color {
    let mut background = slot.style.background_color;
    for &(prop, node) in &slot.bindings {
        if prop == AnimationProp::BackgroundColor
            && let AnimationValue::Color(c) = animator.eval(node)
        {
            background = Color(c);
        }
    }
    background
}

fn dynamic_opacity(slot: &Slot, animator: &Animator) -> f32 {
    let mut opacity = slot.style.opacity * crate::visual::filter_opacity(&slot.style);
    for &(prop, node) in &slot.bindings {
        if prop == AnimationProp::Opacity {
            opacity = animator.eval(node).number().clamp(0.0, 1.0);
        }
    }
    opacity
}

/// The transform list with animated entries, as a Core Animation matrix.
fn dynamic_transform(slot: &Slot, animator: &Animator) -> CATransform3D {
    let mut overrides = [None; nsh_core::MAX_TRANSFORMS];
    for &(prop, node) in &slot.bindings {
        if let AnimationProp::Transform(i) = prop
            && let Some(o) = overrides.get_mut(i as usize)
        {
            *o = Some(animator.eval(node).number());
        }
    }
    compute_transform(slot, &overrides)
}

/// Writes the view's current dynamic transform, sticky shift included,
/// unless the layer already has it, and keeps `applied` in step.
fn write_dynamic_transform(slot: &mut Slot, animator: &Animator) {
    let transform = dynamic_transform(slot, animator);
    let layer = slot.native.view().layer();
    if !transform_eq(&layer.transform(), &transform) {
        layer.setTransform(transform);
    }
    slot.applied.transform = Some(transform);
}

fn compute_transform(
    slot: &Slot,
    overrides: &[Option<f32>; nsh_core::MAX_TRANSFORMS],
) -> CATransform3D {
    let mut m = slot.style.transform.matrix(|i| overrides[i]).0;
    // Mirrored lists flip first; their cells flip back last (row vectors).
    let mut flip = translation(0.0, 0.0, 0.0);
    flip[0] = -1.0;
    if slot.mirrored {
        m = mat_mul(&flip, &m);
    }
    if slot.in_mirrored {
        m = mat_mul(&m, &flip);
    }
    let origin = slot.style.transform_origin;
    if origin != nsh_core::TransformOrigin::CENTER {
        // Around the origin rather than the layer's center (its anchor):
        // to the origin, transform, and back (row vectors).
        let size = slot.native.view().bounds().size;
        let (d, dz) = origin.offset(nsh_core::geometry::size(
            Points(size.width as f32),
            Points(size.height as f32),
        ));
        let (dx, dy, dz) = (d.x.0 as CGFloat, d.y.0 as CGFloat, dz.0 as CGFloat);
        m = mat_mul(
            &mat_mul(&translation(-dx, -dy, -dz), &m),
            &translation(dx, dy, dz),
        );
    }
    // A sticky shift is in the parent's coordinates: last in row-vector
    // order, so a mirrored cell's own `scaleX = -1` does not reverse it.
    let (sx, sy) = slot.sticky_shift;
    if sx != 0.0 || sy != 0.0 {
        m = mat_mul(&m, &translation(sx as CGFloat, sy as CGFloat, 0.0));
    }
    CATransform3D {
        m11: m[0],
        m12: m[1],
        m13: m[2],
        m14: m[3],
        m21: m[4],
        m22: m[5],
        m23: m[6],
        m24: m[7],
        m31: m[8],
        m32: m[9],
        m33: m[10],
        m34: m[11],
        m41: m[12],
        m42: m[13],
        m43: m[14],
        m44: m[15],
    }
}

fn transform_eq(a: &CATransform3D, b: &CATransform3D) -> bool {
    let bits = |v: CGFloat| v.to_bits();
    bits(a.m11) == bits(b.m11)
        && bits(a.m12) == bits(b.m12)
        && bits(a.m13) == bits(b.m13)
        && bits(a.m14) == bits(b.m14)
        && bits(a.m21) == bits(b.m21)
        && bits(a.m22) == bits(b.m22)
        && bits(a.m23) == bits(b.m23)
        && bits(a.m24) == bits(b.m24)
        && bits(a.m31) == bits(b.m31)
        && bits(a.m32) == bits(b.m32)
        && bits(a.m33) == bits(b.m33)
        && bits(a.m34) == bits(b.m34)
        && bits(a.m41) == bits(b.m41)
        && bits(a.m42) == bits(b.m42)
        && bits(a.m43) == bits(b.m43)
        && bits(a.m44) == bits(b.m44)
}

fn anim_value_eq(a: AnimationValue, b: AnimationValue) -> bool {
    match (a, b) {
        (AnimationValue::Number(x), AnimationValue::Number(y)) => x.to_bits() == y.to_bits(),
        (AnimationValue::Color(x), AnimationValue::Color(y)) => x == y,
        _ => false,
    }
}

/// Evaluates a shader view's `CanvasArg` bindings into `slot.applied.shader_args`
/// and returns true if any slot differs from the previous evaluation.
fn update_shader_args(slot: &mut Slot, animator: &Animator) -> bool {
    let mut changed = false;
    let mut count = 0usize;
    for &(prop, node) in &slot.bindings {
        let AnimationProp::CanvasArg(k) = prop else {
            continue;
        };
        let value = animator.eval(node);
        match slot.applied.shader_args.get_mut(count) {
            Some((prev_k, prev_v)) if *prev_k == k && anim_value_eq(*prev_v, value) => {}
            Some(entry) => {
                *entry = (k, value);
                changed = true;
            }
            None => {
                slot.applied.shader_args.push((k, value));
                changed = true;
            }
        }
        count += 1;
    }
    if slot.applied.shader_args.len() != count {
        slot.applied.shader_args.truncate(count);
        changed = true;
    }
    changed
}

/// A translation matrix (row vectors, as Core Animation).
fn translation(x: CGFloat, y: CGFloat, z: CGFloat) -> [CGFloat; 16] {
    [
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, //
        x, y, z, 1.0,
    ]
}

/// `a × b` of row-major 4×4 matrices.
fn mat_mul(a: &[CGFloat; 16], b: &[CGFloat; 16]) -> [CGFloat; 16] {
    let mut out = [0.0; 16];
    for r in 0..4 {
        for c in 0..4 {
            out[r * 4 + c] = (0..4).map(|k| a[r * 4 + k] * b[k * 4 + c]).sum();
        }
    }
    out
}

/// `t` scaled by `f` around the layer's center.
fn scaled_transform(t: &CATransform3D, f: CGFloat) -> CATransform3D {
    let mut out = *t;
    for v in [
        &mut out.m11,
        &mut out.m12,
        &mut out.m13,
        &mut out.m21,
        &mut out.m22,
        &mut out.m23,
    ] {
        *v *= f;
    }
    out
}

/// The style to shape a view's decoration by when its border color is
/// bound: the bound color in place of the static one, and the layers for it
/// made even while it is transparent (it may not stay so).
fn bound_style(slot: &Slot, animator: &Animator) -> Option<ViewStyle> {
    let node = slot
        .bindings
        .iter()
        .find_map(|&(p, node)| (p == AnimationProp::BorderColor).then_some(node))?;
    let mut style = slot.style.clone();
    if let AnimationValue::Color(c) = animator.eval(node) {
        style.borders.colors = [Color(c | 0xff); 4];
    }
    Some(style)
}

/// Bound border colors onto the layers made for them.
fn apply_bound_decor(slot: &Slot, animator: &Animator) {
    let view = slot.native.view();
    for &(prop, node) in &slot.bindings {
        if prop == AnimationProp::BorderColor
            && let AnimationValue::Color(c) = animator.eval(node)
        {
            slot.decor.set_border_color(view, Color(c))
        }
    }
}

/// Opacity, background color, border color, text color, canvas slots and
/// transform: static values overridden by animated bindings. Skips Obj-C
/// setters whose values match `slot.applied` unless `force` is true (restyle,
/// rebind, mirror change, or animation reset). Returns `(changed, untransformed)`,
/// where `untransformed` is true when the view's transform went back to the
/// identity, which UIKit lays nothing out for ([`Mounter::untransformed`]).
fn apply_dynamic(slot: &mut Slot, animator: &Animator, force: bool) -> (bool, bool) {
    if force {
        slot.applied = AppliedDynamic::default();
    }
    let mut changed = false;
    let mut has_canvas = false;
    let mut bound_opacity: Option<f32> = None;
    let mut bound_background: Option<Color> = None;
    let mut bound_border_color: Option<Color> = None;
    let mut bound_text_color: Option<Color> = None;
    let mut overrides = [None; nsh_core::MAX_TRANSFORMS];
    let mut has_transform = false;
    for &(prop, node) in &slot.bindings {
        match prop {
            AnimationProp::CanvasArg(_) => has_canvas = true,
            AnimationProp::Opacity => {
                bound_opacity = Some(animator.eval(node).number().clamp(0.0, 1.0));
            }
            AnimationProp::BackgroundColor => {
                if let AnimationValue::Color(c) = animator.eval(node) {
                    bound_background = Some(Color(c));
                }
            }
            AnimationProp::BorderColor => {
                if let AnimationValue::Color(c) = animator.eval(node) {
                    bound_border_color = Some(Color(c));
                }
            }
            AnimationProp::Color => {
                if bound_text_color.is_none()
                    && let AnimationValue::Color(c) = animator.eval(node)
                {
                    bound_text_color = Some(Color(c));
                }
            }
            AnimationProp::Transform(i) => {
                if let Some(o) = overrides.get_mut(i as usize) {
                    *o = Some(animator.eval(node).number());
                    has_transform = true;
                }
            }
            AnimationProp::StickyTop
            | AnimationProp::StickyLeft
            | AnimationProp::ComponentSlot(_) => {}
        }
    }
    if (has_canvas || force)
        && let Native::Canvas(canvas) = &slot.native
    {
        changed |= canvas.set_values(slot.bindings.iter().filter_map(|&(prop, node)| match prop {
            AnimationProp::CanvasArg(k) => Some((k, animator.eval(node))),
            _ => None,
        }));
    }
    let view = slot.native.view();
    if force || bound_opacity.is_some() || slot.applied.opacity.is_none() {
        let opacity = bound_opacity
            .unwrap_or_else(|| slot.style.opacity * crate::visual::filter_opacity(&slot.style));
        let bits = opacity.to_bits();
        if force || slot.applied.opacity != Some(bits) {
            slot.applied.opacity = Some(bits);
            view.setAlpha(opacity as CGFloat);
            changed = true;
        }
    }
    if force || bound_background.is_some() || slot.applied.background.is_none() {
        let bg = bound_background.unwrap_or(slot.style.background_color);
        if force || slot.applied.background != Some(bg) {
            slot.applied.background = Some(bg);
            // `backgroundClip: "text"`: the text paints it inside its
            // glyphs, the box none.
            let clipped = slot
                .style
                .effects
                .as_deref()
                .filter(|e| e.background_clip_text);
            if let Native::Text(text) = &slot.native {
                text.set_clipped_background(clipped.map(|e| (bg, &e.background_images[..])));
            }
            let box_bg = if clipped.is_some() {
                Color::TRANSPARENT
            } else {
                bg
            };
            slot.decor.set_background(view, box_bg);
            if let Native::Web(web) = &slot.native {
                web.set_background(bg);
            }
            changed = true;
        }
    }
    let mut untransformed = false;
    if force || has_transform || slot.applied.transform.is_none() {
        let transform = compute_transform(slot, &overrides);
        if force
            || slot
                .applied
                .transform
                .is_none_or(|prev| !transform_eq(&prev, &transform))
        {
            let layer = view.layer();
            untransformed = transform.is_identity() && !layer.transform().is_identity();
            slot.applied.transform = Some(transform);
            layer.setTransform(transform);
            changed = true;
        }
    }
    if let Some(color) = bound_border_color {
        if force || slot.applied.border_color != Some(color) {
            slot.applied.border_color = Some(color);
            slot.decor.set_border_color(view, color);
            changed = true;
        }
    } else {
        slot.applied.border_color = None;
    }
    if let Native::Text(text) = &slot.native
        && (force || slot.applied.text_color != Some(bound_text_color))
    {
        slot.applied.text_color = Some(bound_text_color);
        text.set_color(bound_text_color);
        changed = true;
    }
    (changed, untransformed)
}

/// Runs `f` in a UIKit animation of `view` following `t`; on the
/// keyboard's curve, `keyboard` says how it moves. Returns the animation's
/// expected running duration in milliseconds (excluding delay).
fn animate(
    t: &LayoutTransition,
    keyboard: &KeyboardMotion,
    view: &UIView,
    mtm: MainThreadMarker,
    f: impl Fn() + 'static,
    done: Option<Rc<dyn Fn()>>,
) -> f64 {
    let block = block2::RcBlock::new(f);
    let completion = done
        .clone()
        .map(|done| block2::RcBlock::new(move |_finished: objc2::runtime::Bool| done()));
    let completion = completion.as_deref();
    let animator_done = |animator: &UIViewPropertyAnimator| {
        if let Some(done) = done.clone() {
            animator.addCompletion(&block2::RcBlock::new(
                move |_: objc2_ui_kit::UIViewAnimatingPosition| done(),
            ));
        }
    };
    let (duration, delay) = (t.run_ms() as f64 / 1000.0, t.delay_ms as f64 / 1000.0);
    let base = UIViewAnimationOptions::BeginFromCurrentState
        | UIViewAnimationOptions::AllowUserInteraction;
    match t.curve {
        // The keyboard's own spring, from when it started to move.
        LayoutCurve::Keyboard => {
            keyboard.aligned(view, || {
                UIView::animateWithDuration_delay_options_animations_completion(
                    duration,
                    delay,
                    keyboard.options(),
                    &block,
                    completion,
                    mtm,
                )
            });
            duration * 1000.0
        }
        LayoutCurve::FittedSpring { damping_ratio } => {
            UIView::animateWithDuration_delay_usingSpringWithDamping_initialSpringVelocity_options_animations_completion(
                duration,
                delay,
                damping_ratio as CGFloat,
                0.0,
                base,
                &block,
                completion,
                mtm,
            );
            duration * 1000.0
        }
        // UIKit's own spring of the same physics, which UIKit times by the
        // physics (`duration`, the time it settles in, is left aside).
        LayoutCurve::Spring(spring) => {
            let timing = UISpringTimingParameters::initWithMass_stiffness_damping_initialVelocity(
                UISpringTimingParameters::alloc(mtm),
                spring.mass as CGFloat,
                spring.stiffness as CGFloat,
                spring.damping as CGFloat,
                CGVector { dx: 0.0, dy: 0.0 },
            );
            let animator = UIViewPropertyAnimator::initWithDuration_timingParameters(
                UIViewPropertyAnimator::alloc(mtm),
                duration,
                ProtocolObject::from_ref(&*timing),
            );
            let actual = animator.duration();
            animator.addAnimations(&block);
            animator_done(&animator);
            animator.startAnimationAfterDelay(delay);
            duration.max(actual) * 1000.0
        }
        // UIKit's cubic timing of the same control points.
        LayoutCurve::Bezier([x1, y1, x2, y2]) => {
            let timing = UICubicTimingParameters::initWithControlPoint1_controlPoint2(
                UICubicTimingParameters::alloc(mtm),
                CGPoint::new(x1 as CGFloat, y1 as CGFloat),
                CGPoint::new(x2 as CGFloat, y2 as CGFloat),
            );
            let animator = UIViewPropertyAnimator::initWithDuration_timingParameters(
                UIViewPropertyAnimator::alloc(mtm),
                duration,
                ProtocolObject::from_ref(&*timing),
            );
            animator.addAnimations(&block);
            animator_done(&animator);
            animator.startAnimationAfterDelay(delay);
            duration * 1000.0
        }
        curve => {
            let curve = match curve {
                LayoutCurve::Linear => UIViewAnimationOptions::CurveLinear,
                LayoutCurve::EaseIn => UIViewAnimationOptions::CurveEaseIn,
                LayoutCurve::EaseOut => UIViewAnimationOptions::CurveEaseOut,
                _ => UIViewAnimationOptions::CurveEaseInOut,
            };
            UIView::animateWithDuration_delay_options_animations_completion(
                duration,
                delay,
                base | curve,
                &block,
                completion,
                mtm,
            );
            duration * 1000.0
        }
    }
}

/// `t` with its spring damped enough to stop at its end: a view shrinking
/// away past zero would show mirrored.
fn without_overshoot(mut t: LayoutTransition) -> LayoutTransition {
    match &mut t.curve {
        LayoutCurve::FittedSpring { damping_ratio } => *damping_ratio = damping_ratio.max(1.0),
        LayoutCurve::Spring(s) => s.damping = s.damping.max(2.0 * (s.stiffness * s.mass).sqrt()),
        _ => {}
    }
    t
}

/// The app is done with `slot`'s view, which still shows while its removal
/// animates: nothing reaches it any more, as when a view leaves its window.
/// `whole`: it is the view that animates, with all that is in it.
fn retire(slot: &mut Slot, whole: bool, mtm: MainThreadMarker) {
    match &mut slot.native {
        Native::Video(video) => video.silence(),
        Native::Web(web) => web.silence(),
        Native::Stack(stack) => {
            for swipe in crate::navigation::back_swipes(&stack.nav) {
                swipe.setEnabled(false);
            }
        }
        _ => {}
    }
    let view = slot.native.view();
    view.setUserInteractionEnabled(false);
    // Those that run are cancelled.
    for recognizer in view.gestureRecognizers().iter().flatten() {
        recognizer.setEnabled(false);
    }
    match view.downcast_ref::<NshView>() {
        Some(view) => view.retire(),
        None => view.setAccessibilityElementsHidden(true, mtm),
    }
    if whole || view.isFirstResponder() || matches!(slot.native, Native::Input(_)) {
        view.endEditing(true);
    }
}

/// The user asked for less motion: pages and dialogs come and go with
/// UIKit's own motion, not through their `transitionShader`.
/// What a split's native component shows: the view its controller's view
/// fills ([`crate::split::SplitHost::holder`]).
struct SplitHolder(Retained<UIView>);

impl crate::component::NativeComponent for SplitHolder {
    fn view(&self) -> &UIView {
        &self.0
    }

    fn set_prop(&mut self, _name: &str, _value: Option<&nsh_core::JsonValue>) {}
}

/// The page on top of `split`'s compact stack.
fn compact_top(split: &crate::split::SplitHost) -> Option<NodeId> {
    split
        .compact
        .nav
        .topViewController()
        .and_then(|c| c.downcast::<crate::navigation::ScreenController>().ok())
        .map(|c| c.screen_id())
}

pub(crate) fn reduce_motion() -> bool {
    objc2_ui_kit::UIAccessibilityIsReduceMotionEnabled()
}

#[cfg(test)]
mod tests {
    use nsh_core::geometry::px;
    use objc2::{AnyThread, DefinedClass};

    use super::*;

    objc2::define_class!(
        /// A layer that counts the transforms set on it.
        #[unsafe(super(CALayer, objc2_foundation::NSObject))]
        #[ivars = Cell<usize>]
        #[name = "NshTestCountingLayer"]
        struct CountingLayer;

        impl CountingLayer {
            #[unsafe(method(setTransform:))]
            fn set_transform(&self, t: CATransform3D) {
                self.ivars().set(self.ivars().get() + 1);
                // SAFETY: CALayer's `setTransform:` with a transform.
                let _: () = unsafe { objc2::msg_send![super(self), setTransform: t] };
            }
        }
    );

    impl CountingLayer {
        fn new() -> Retained<Self> {
            let this = Self::alloc().set_ivars(Cell::new(0));
            // SAFETY: CALayer's designated initializer.
            unsafe { objc2::msg_send![super(this), init] }
        }

        fn sets(&self) -> usize {
            self.ivars().get()
        }
    }

    /// A layer reads back the exact transform a pin set: what lets
    /// `pin_layer` skip a transform the layer already has.
    #[test]
    fn a_layer_reads_back_the_transform_it_was_given() {
        let layer = CALayer::new();
        for (x, y) in [(0.0, 33.3), (12.345_679, 0.0), (0.0, -0.1), (0.0, 1.0e7)] {
            let t = CATransform3D::new_translation(x as f32 as CGFloat, y as f32 as CGFloat, 0.0);
            layer.setTransform(t);
            assert!(transform_eq(&layer.transform(), &t), "{x}, {y}");
        }
    }

    /// Three section headers, each pushed out by the next: as the list
    /// scrolls past them, the headers resting at either end of their
    /// travel keep their transform, so a pin sets only the moving one's.
    #[test]
    fn sticky_cells_at_rest_keep_their_transform() {
        let header = |start: f32, end: f32| {
            let mut c = StickyCell::default();
            c.start = Points(start);
            c.end = Points(end);
            c
        };
        let cells = [
            header(0.0, 100.0),
            header(100.0, 200.0),
            header(200.0, f32::INFINITY),
        ];
        let layers = [
            CountingLayer::new(),
            CountingLayer::new(),
            CountingLayer::new(),
        ];
        for step in 0..=30 {
            let offset = Points(step as f32 * 10.0);
            let origin = nsh_core::geometry::point(Points::ZERO, offset);
            for (c, layer) in cells.iter().zip(&layers) {
                let shift = c.shift(origin, false, Points::ZERO);
                let pin =
                    CATransform3D::new_translation(shift.x.0 as CGFloat, shift.y.0 as CGFloat, 0.0);
                if !transform_eq(&layer.transform(), &pin) {
                    layer.setTransform(pin);
                }
            }
            // Each header sticks within its section.
            for (c, layer) in cells.iter().zip(&layers) {
                let travel = c.end.0 - c.start.0;
                let t = (offset.0 - c.start.0).clamp(0.0, travel);
                assert_eq!(layer.transform().m42, t as CGFloat);
            }
        }
        // 93 pins, but one header moves at a time: 10 steps each for the
        // first two, 10 for the last (from 210 on).
        let sets: usize = layers.iter().map(|l| l.sets()).sum();
        assert_eq!(sets, 30);
    }

    /// A mirrored cell's `scaleX = -1` comes before its sticky shift in
    /// row-vector order: the shift is in its parent's coordinates and is
    /// not reversed.
    #[test]
    fn a_mirrored_cells_sticky_shift_stays_in_parent_coordinates() {
        let mut flip = translation(0.0, 0.0, 0.0);
        flip[0] = -1.0;
        let base = mat_mul(&translation(3.0, 5.0, 0.0), &flip);
        let pinned = mat_mul(&base, &translation(12.0, 4.0, 0.0));
        let t = CATransform3D {
            m11: pinned[0],
            m12: pinned[1],
            m13: pinned[2],
            m14: pinned[3],
            m21: pinned[4],
            m22: pinned[5],
            m23: pinned[6],
            m24: pinned[7],
            m31: pinned[8],
            m32: pinned[9],
            m33: pinned[10],
            m34: pinned[11],
            m41: pinned[12],
            m42: pinned[13],
            m43: pinned[14],
            m44: pinned[15],
        };
        assert_eq!((t.m11, t.m41, t.m42), (-1.0, 9.0, 9.0));
    }

    #[test]
    fn only_an_opaque_view_covering_the_viewport_supplies_a_backdrop() {
        let viewport = CGSize::new(390.0, 844.0);
        let full = CGRect::new(CGPoint::ZERO, viewport);
        for color in [Color::BLACK, Color::rgba(242, 242, 247, 255)] {
            assert_eq!(opaque_backdrop(full, viewport, color), Some(color));
        }
        assert_eq!(opaque_backdrop(full, viewport, Color::TRANSPARENT), None);
        assert_eq!(
            opaque_backdrop(full, viewport, Color::rgba(0, 0, 0, 254)),
            None
        );
        let shifted = CGRect::new(CGPoint::new(1.0, 0.0), full.size);
        assert_eq!(opaque_backdrop(shifted, viewport, Color::BLACK), None);
        assert_eq!(
            opaque_backdrop(full, CGSize::new(844.0, 390.0), Color::BLACK),
            None
        );
    }

    #[test]
    fn a_new_input_has_its_layout_before_insertion() {
        let frame = Bounds::new(point(px(12.0), px(20.0)), size(px(240.0), px(36.0)));
        let content = Bounds::new(point(px(12.0), px(8.0)), size(px(216.0), px(20.0)));
        let items = vec![
            MountItem::Create {
                id: 2,
                kind: ViewKind::Input,
            },
            MountItem::Insert {
                parent: nsh_core::ROOT_ID,
                child: 2,
                before: None,
            },
            MountItem::Frame { id: 2, frame },
            MountItem::InputContent { id: 2, content },
        ];

        assert_eq!(
            initial_input_layouts(&items).get(&2),
            Some(&InitialInputLayout {
                frame: Some(frame),
                content: Some(content),
            })
        );
    }

    /// A first mount's children arrive after the content size does; judged
    /// once they are in place, a row wider than the viewport keeps its width.
    #[test]
    fn a_row_wider_than_the_viewport_keeps_its_width() {
        assert_eq!(settled_content_width(320.0, 400.0, true), 400.0);
    }

    /// A width left behind by an earlier layout, with nothing inside reaching
    /// it, narrows to the viewport: the page would pan over nothing.
    #[test]
    fn a_stale_extent_narrows_to_the_viewport() {
        assert_eq!(settled_content_width(320.0, 500.0, false), 320.0);
    }

    /// A narrowed scroll view keeps the viewport while nothing reaches it, and
    /// takes the core's width back once a later batch widens a row. The core
    /// sends no new size for that batch, so the judgement is made again here.
    #[test]
    fn a_narrowed_view_takes_the_core_width_back_once_a_row_grows() {
        assert_eq!(narrowed_width(320.0, 500.0, false), 320.0);
        assert_eq!(narrowed_width(320.0, 500.0, true), 500.0);
    }

    /// A node switched to horizontal (or given a zoom view) is no longer
    /// judged: the width narrowed while it was vertical describes nothing it
    /// holds now, and giving 500 back to 600 points of horizontal content
    /// would leave the last 100 unreachable.
    #[test]
    fn a_scroll_view_that_stops_being_vertical_is_not_judged() {
        assert!(still_judged(false, false));
        assert!(!still_judged(true, false));
        assert!(!still_judged(false, true));
    }

    /// Content that fits is left alone.
    #[test]
    fn content_within_the_viewport_is_left_alone() {
        assert_eq!(settled_content_width(320.0, 100.0, false), 100.0);
    }

    /// The judgement reads the children's frames, so it only means anything
    /// after they are in place: the same scroll view keeps a 400pt row it was
    /// sent a size for before the row existed, and narrows a 500pt size over
    /// children that fit.
    #[test]
    fn the_judgement_reads_the_frames_that_are_in_place() {
        // No window is involved: frames and a content size only. UIKit still
        // wants the main thread, so this skips where the test thread is not
        // it (a plain `cargo test`) and runs under `nsh test`.
        let Some(mtm) = MainThreadMarker::new() else {
            eprintln!("skipped: UIKit views need the main thread");
            return;
        };
        let scroll = UIScrollView::new(mtm);
        scroll.setFrame(CGRect::new(CGPoint::ZERO, CGSize::new(320.0, 200.0)));
        let row = UIView::new(mtm);
        scroll.addSubview(&row);

        // The content size arrived before the row's frame did.
        row.setFrame(CGRect::new(CGPoint::ZERO, CGSize::new(400.0, 50.0)));
        assert_eq!(
            settled_content_width(320.0, 400.0, reaches_beyond(&scroll, 320.5)),
            400.0
        );

        // A wider size over a row that fits: narrowed to the viewport.
        row.setFrame(CGRect::new(CGPoint::ZERO, CGSize::new(300.0, 50.0)));
        assert_eq!(
            settled_content_width(320.0, 500.0, reaches_beyond(&scroll, 320.5)),
            320.0
        );
    }

    /// iOS 26 moves a scroll view's refresh control under a large title into
    /// an untagged container: the control still names its own scroll view,
    /// never node 0 from the container.
    #[test]
    #[ignore = "requires a UIKit main-thread harness"]
    fn a_reparented_refresh_control_names_its_scroll_view() {
        let mtm = MainThreadMarker::new().expect(
            "UIKit views need the main thread: run this test from a UIKit main-thread harness, not a plain `cargo test` thread",
        );
        let scroll = UIScrollView::new(mtm);
        scroll.setTag(6);
        let control = refresh_control(6, mtm);
        scroll.setRefreshControl(Some(&control));
        assert_eq!(refresh_owner(&control), 6);

        let container = UIView::new(mtm);
        scroll.addSubview(&container);
        container.addSubview(&control);
        assert_eq!(control.superview().map(|v| v.tag()), Some(0));
        assert_eq!(refresh_owner(&control), 6);
    }

    /// Only the control a scroll view holds now refreshes it: one it replaced,
    /// or one of a deleted view whose id a new view took, is not it.
    #[test]
    #[ignore = "requires a UIKit main-thread harness"]
    fn only_the_held_refresh_control_refreshes() {
        let mtm = MainThreadMarker::new().expect(
            "UIKit views need the main thread: run this test from a UIKit main-thread harness, not a plain `cargo test` thread",
        );
        let (old, new) = (refresh_control(6, mtm), refresh_control(6, mtm));
        let held = Refresh::Native(new.clone());
        assert!(holds_refresh(Some(&held), &new));
        assert!(!holds_refresh(Some(&held), &old));
        // Deleted, or switched to a pull detected here.
        assert!(!holds_refresh(None, &new));
        let custom = Refresh::Custom {
            spinner: None,
            refreshing: false,
        };
        assert!(!holds_refresh(Some(&custom), &new));
    }

    /// Input `testID` and `accessibilityLabel` attach to the hosted UIKit
    /// editor (`UITextField` / `UITextView`), survive `multiline` editor
    /// swaps in both directions (including cleared labels), and are targeted
    /// by `Command::AccessibilityFocus`.
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn input_accessibility_attaches_to_editor_and_survives_multiline_swap() {
        use dispatch2::MainThreadBound;
        use nsh_core::{InputConfig, MountBatch, ViewProps, prelude::*};
        use objc2::ClassType;
        use objc2_foundation::NSObjectProtocol;
        use objc2_ui_kit::{
            NSObjectUIAccessibility, UIAccessibilityIdentification, UITextField, UITextView,
        };

        struct NoopSink;
        impl nsh_engine::MountSink for NoopSink {
            fn submit(&self, _batch: MountBatch) {}
        }

        #[component]
        fn EmptyApp() -> impl IntoElement {
            view()
        }

        // SAFETY: the root, mounter, and UIKit editors are created, exercised,
        // and dropped exclusively on this test thread, never attached to a UIWindow.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };

        let engine = nsh_engine::Engine::start(
            nsh_engine::EngineConfig::new(
                nsh_engine::App::Rust(nsh_engine::Root::of::<EmptyApp>()),
            ),
            crate::text::CoreTextEngine::default,
            NoopSink,
        )
        .expect("engine starts");
        let root = UIView::new(mtm);
        let shared = SharedMounter::new(MainThreadBound::new(RefCell::new(None), mtm));
        let mut mounter = Mounter::new(
            mtm,
            root,
            &engine,
            shared.clone(),
            None,
            std::sync::Arc::new(nsh_engine::Access::default()),
            crate::component::Components::default(),
        );

        let id = 10;
        let mut props = ViewProps::default();
        props.test_id = Some("composer".into());
        props.accessibility.label = Some("Message input".into());
        mounter.apply(MountBatch {
            items: vec![
                MountItem::Create {
                    id,
                    kind: ViewKind::Input,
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
        });

        let assert_editor_a11y = |mounter: &Mounter, multiline: bool, want_label: Option<&str>| {
            let slot = mounter.slot(id).expect("input slot");
            let Native::Input(input) = &slot.native else {
                panic!("expected Native::Input");
            };
            let editor = input.editor_view();
            let container = input.view();
            assert!(
                std::ptr::eq(slot.native.accessibility_view(), editor),
                "accessibility_view() must return the hosted UIKit editor"
            );
            assert!(
                !std::ptr::eq(editor, container),
                "hosted UIKit editor must be distinct from the outer wrapper"
            );
            if multiline {
                assert!(
                    editor.isKindOfClass(UITextView::class()),
                    "multiline input must host UITextView"
                );
            } else {
                assert!(
                    editor.isKindOfClass(UITextField::class()),
                    "single-line input must host UITextField"
                );
            }
            assert_eq!(
                editor.accessibilityIdentifier().map(|s| s.to_string()),
                Some("composer".to_owned()),
            );
            assert_eq!(
                editor.accessibilityLabel(mtm).map(|s| s.to_string()),
                want_label.map(str::to_owned),
            );
            assert_eq!(container.accessibilityIdentifier(), None);
            assert_eq!(container.accessibilityLabel(mtm), None);
        };

        assert_editor_a11y(&mounter, false, Some("Message input"));

        // Label-only update reaches the hosted UITextField.
        mounter.apply(MountBatch {
            items: vec![MountItem::AccessibilityLabel {
                id,
                label: Some("Draft".into()),
            }],
        });
        assert_editor_a11y(&mounter, false, Some("Draft"));

        // Switching single-line -> multiline preserves identifier and label on UITextView.
        let mut multi = InputConfig::default();
        multi.multiline = true;
        mounter.apply(MountBatch {
            items: vec![MountItem::Input {
                id,
                config: Box::new(multi),
            }],
        });
        assert_editor_a11y(&mounter, true, Some("Draft"));

        // Clearing accessibilityLabel updates UITextView and survives switching back to UITextField.
        mounter.apply(MountBatch {
            items: vec![MountItem::AccessibilityLabel { id, label: None }],
        });
        assert_editor_a11y(&mounter, true, None);

        let single = InputConfig::default();
        mounter.apply(MountBatch {
            items: vec![
                MountItem::Input {
                    id,
                    config: Box::new(single),
                },
                MountItem::Command {
                    id,
                    command: Command::AccessibilityFocus,
                },
            ],
        });
        assert_editor_a11y(&mounter, false, None);

        drop(mounter);
        drop(engine);
        if let Ok(bound) = std::sync::Arc::try_unwrap(shared) {
            let _ = bound.into_inner(mtm);
        }
    }

    /// The keyboard moves the page for an editor's sink only while the
    /// editor's viewport is under it: an editor the app keeps above the
    /// keyboard stays where it is when its caret is scrolled out, though the
    /// sink then reaches past the viewport. One under the keyboard, and an
    /// input the app draws, keep their margin above it.
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn a_sink_moves_the_page_no_further_than_its_viewport() {
        use dispatch2::MainThreadBound;
        use nsh_core::{
            InputConfig, MountBatch,
            geometry::{Bounds, point, px, size},
            prelude::*,
        };

        struct NoopSink;
        impl nsh_engine::MountSink for NoopSink {
            fn submit(&self, _batch: MountBatch) {}
        }

        #[component]
        fn EmptyApp() -> impl IntoElement {
            view()
        }

        // SAFETY: as in the tests above, all on this thread, no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let engine = nsh_engine::Engine::start(
            nsh_engine::EngineConfig::new(
                nsh_engine::App::Rust(nsh_engine::Root::of::<EmptyApp>()),
            ),
            crate::text::CoreTextEngine::default,
            NoopSink,
        )
        .expect("engine starts");
        // In the window's place: the root is measured in it.
        let host = UIView::new(mtm);
        let root = UIView::new(mtm);
        let whole = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(300.0, 400.0));
        host.setFrame(whole);
        root.setFrame(whole);
        host.addSubview(&root);
        let shared = SharedMounter::new(MainThreadBound::new(RefCell::new(None), mtm));
        let mut mounter = Mounter::new(
            mtm,
            root.clone(),
            &engine,
            shared.clone(),
            None,
            std::sync::Arc::new(nsh_engine::Access::default()),
            crate::component::Components::default(),
        );

        let (viewport, input) = (10, 11);
        let frame = |id, y: f32, height: f32| MountItem::Frame {
            id,
            frame: Bounds::new(point(px(0.0), px(y)), size(px(300.0), px(height))),
        };
        let config = |sink: bool| {
            let mut config = InputConfig::default();
            config.multiline = true;
            if sink {
                config.caret_hidden = true;
                config.style.color = nsh_core::Color::TRANSPARENT;
            }
            MountItem::Input {
                id: input,
                config: Box::new(config),
            }
        };
        let mut clips = ViewStyle::default();
        clips.overflow_hidden = true;
        mounter.apply(MountBatch {
            items: vec![
                MountItem::Create {
                    id: viewport,
                    kind: ViewKind::View,
                },
                MountItem::Create {
                    id: input,
                    kind: ViewKind::Input,
                },
                MountItem::Insert {
                    parent: nsh_core::ROOT_ID,
                    child: viewport,
                    before: None,
                },
                MountItem::Insert {
                    parent: viewport,
                    child: input,
                    before: None,
                },
                MountItem::ViewStyle {
                    id: viewport,
                    style: Box::new(clips),
                },
                config(true),
                MountItem::InputContent {
                    id: input,
                    content: Bounds::new(point(px(0.0), px(0.0)), size(px(300.0), px(16.0))),
                },
                frame(viewport, 0.0, 300.0),
                frame(input, 100.0, 16.0),
            ],
        });
        // The keyboard's top is at 300, the viewport's end.
        mounter.focused = Some(input);
        // How far the keyboard moves the page from where it lies: with no
        // window the keyboard's top is not measured in a page moved before.
        let mut panned = |items: Vec<MountItem>| {
            mounter.keyboard = 0.0;
            mounter.pan_for_keyboard(&KeyboardMotion::now(0.0));
            mounter.apply(MountBatch { items });
            mounter.keyboard = 100.0;
            mounter.pan_for_keyboard(&KeyboardMotion::now(0.0));
            root.bounds().origin.y
        };
        assert_eq!(panned(vec![]), 0.0, "the caret is in sight");
        assert_eq!(
            panned(vec![frame(input, 299.0, 16.0)]),
            0.0,
            "scrolled out below: the sink is held at the viewport's end"
        );

        // An editor the app leaves under the keyboard shows its caret.
        assert_eq!(
            panned(vec![frame(viewport, 0.0, 400.0), frame(input, 340.0, 16.0)]),
            68.0,
            "with a margin while the viewport has it"
        );
        assert_eq!(
            panned(vec![frame(viewport, 0.0, 340.0), frame(input, 324.0, 16.0)]),
            52.0,
            "the last line keeps the margin too"
        );
        assert_eq!(
            panned(vec![frame(input, 339.0, 16.0)]),
            52.0,
            "scrolled out: no further than the viewport's end and the margin"
        );
        assert_eq!(
            panned(vec![frame(viewport, 0.0, 300.0)]),
            0.0,
            "back once the app makes room"
        );

        // A field that shows its text keeps its margin.
        assert_eq!(panned(vec![config(false), frame(input, 284.0, 16.0)]), 12.0);

        drop(mounter);
        drop(engine);
        if let Ok(bound) = std::sync::Arc::try_unwrap(shared) {
            let _ = bound.into_inner(mtm);
        }
    }

    /// A rich editor's sink answers accessibility clients from its
    /// editor's text, selection and selection's rects
    /// (`AccessibilityValue::text_selection`, nsh#5292): the value, the
    /// selection UIKit's accessibility reads, the text box's frame, and a
    /// range's text and bounds through `accessibilityTextInputResponder`,
    /// while the sink's own text (the keyboard's context) is untouched.
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn a_sink_answers_accessibility_from_its_editors_text() {
        use dispatch2::MainThreadBound;
        use nsh_core::{
            AccessibilityValue, InputConfig, MountBatch, ViewProps,
            geometry::{Bounds, point, px, size},
            prelude::*,
        };
        use objc2::{msg_send, runtime::AnyObject};
        use objc2_foundation::{NSArray, NSRange, NSString};
        use objc2_ui_kit::{UITextInput, UITextRange, UITextSelectionRect, UITextView};

        struct NoopSink;
        impl nsh_engine::MountSink for NoopSink {
            fn submit(&self, _batch: MountBatch) {}
        }

        #[component]
        fn EmptyApp() -> impl IntoElement {
            view()
        }

        // SAFETY: as in the test above, all on this thread, no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let engine = nsh_engine::Engine::start(
            nsh_engine::EngineConfig::new(
                nsh_engine::App::Rust(nsh_engine::Root::of::<EmptyApp>()),
            ),
            crate::text::CoreTextEngine::default,
            NoopSink,
        )
        .expect("engine starts");
        let root = UIView::new(mtm);
        root.setFrame(CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(300.0, 120.0),
        ));
        let shared = SharedMounter::new(MainThreadBound::new(RefCell::new(None), mtm));
        let mut mounter = Mounter::new(
            mtm,
            root.clone(),
            &engine,
            shared.clone(),
            None,
            std::sync::Arc::new(nsh_engine::Access::default()),
            crate::component::Components::default(),
        );

        // The sink: multiline, no caret, transparent text, at the caret.
        let id = 10;
        let mut sink = InputConfig::default();
        sink.multiline = true;
        sink.caret_hidden = true;
        sink.style.color = nsh_core::Color::TRANSPARENT;
        let props = |value: Option<AccessibilityValue>| {
            let mut props = ViewProps::default();
            props.accessibility.value = value;
            MountItem::ViewProps {
                id,
                props: Box::new(props),
            }
        };
        mounter.apply(MountBatch {
            items: vec![
                MountItem::Create {
                    id,
                    kind: ViewKind::Input,
                },
                MountItem::Insert {
                    parent: nsh_core::ROOT_ID,
                    child: id,
                    before: None,
                },
                MountItem::Input {
                    id,
                    config: Box::new(sink),
                },
                MountItem::Frame {
                    id,
                    frame: Bounds::new(point(px(60.0), px(30.0)), size(px(1.0), px(16.0))),
                },
                props(None),
            ],
        });
        let editor = || {
            let Some(super::Slot {
                native: Native::Input(input),
                ..
            }) = mounter.slot(id)
            else {
                panic!("expected Native::Input");
            };
            input.editor_view().retain()
        };
        let view = editor();
        assert!(
            view.downcast_ref::<UITextView>().is_some(),
            "a multiline input hosts a text view"
        );
        let value = |v: &UIView| -> Option<String> {
            // SAFETY: UIAccessibility's getter.
            let s: Option<Retained<NSString>> = unsafe { msg_send![v, accessibilityValue] };
            s.map(|s| s.to_string())
        };
        let selected = |v: &UIView| -> NSRange {
            // SAFETY: the sink's override (UITextView's selection before
            // UIKit's accessibility loads).
            unsafe { msg_send![v, _accessibilitySelectedTextRange] }
        };
        let responder = |v: &UIView| -> Option<Retained<AnyObject>> {
            // SAFETY: the sink's override (UIAccessibility, iOS 18.1).
            unsafe { msg_send![v, accessibilityTextInputResponder] }
        };

        // Without the editor's model: the sink's own text and selection.
        assert_eq!(value(&view).unwrap_or_default(), "");
        assert_ne!(
            selected(&view),
            NSRange::new(3, 4),
            "the sink's own selection"
        );
        assert!(responder(&view).is_none());

        mounter.apply(MountBatch {
            items: vec![props(Some(AccessibilityValue {
                text: Some("Hello wörld".into()),
                text_selection: Some((3, 7)),
                text_selection_rects: vec![Bounds::new(
                    point(px(-36.0), px(0.0)),
                    size(px(40.0), px(16.0)),
                )]
                .into(),
                ..Default::default()
            }))],
        });
        assert_eq!(value(&view).as_deref(), Some("Hello wörld"));
        assert_eq!(selected(&view), NSRange::new(3, 4));
        // SAFETY: UIAccessibility's getter.
        let frame: CGRect = unsafe { msg_send![&*view, accessibilityFrame] };
        assert_eq!(
            frame.size,
            CGSize::new(300.0, 120.0),
            "the text box's frame"
        );
        let mirror = responder(&view).expect("a text input responder");
        let mirror: Retained<UITextView> = mirror.downcast().expect("a text view");
        let range = |from: isize, len: isize| -> Retained<UITextRange> {
            let start = mirror
                .positionFromPosition_offset(&mirror.beginningOfDocument(), from)
                .unwrap();
            let end = mirror.positionFromPosition_offset(&start, len).unwrap();
            mirror
                .textRangeFromPosition_toPosition(&start, &end)
                .unwrap()
        };
        assert_eq!(
            mirror
                .textInRange(&range(6, 5))
                .map(|s| s.to_string())
                .as_deref(),
            Some("wörld")
        );
        let rects: Retained<NSArray<UITextSelectionRect>> =
            mirror.selectionRectsForRange(&range(3, 4));
        assert_eq!(rects.len(), 1);
        assert_eq!(
            rects.objectAtIndex(0).rect(),
            CGRect::new(CGPoint::new(-36.0, 0.0), CGSize::new(40.0, 16.0)),
            "relative to the sink, which textInputView is"
        );
        assert!(std::ptr::eq(
            &*mirror.textInputView(),
            mounter.slot(id).unwrap().native.view()
        ));
        assert_eq!(
            mirror.selectionRectsForRange(&range(0, 2)).len(),
            0,
            "no rects off the selection"
        );
        // The keyboard's text is the sink's own.
        // SAFETY: UITextView's getter.
        let own: Retained<NSString> = unsafe { msg_send![&*view, text] };
        assert_eq!(own.to_string(), "");

        // The model gone: the sink answers for itself again.
        mounter.apply(MountBatch {
            items: vec![props(None)],
        });
        assert_eq!(value(&view).unwrap_or_default(), "");
        assert_ne!(
            selected(&view),
            NSRange::new(3, 4),
            "the sink's own selection"
        );
        assert!(responder(&view).is_none());

        // nsh-core sends a new view's props before its input's
        // configuration, which swaps the single-line field for a text view:
        // the editor's text carries over to it.
        let model = || AccessibilityValue {
            text: Some("Hello wörld".into()),
            text_selection: Some((7, 3)),
            ..Default::default()
        };
        let fresh = 11;
        let mut fresh_props = ViewProps::default();
        fresh_props.accessibility.value = Some(model());
        let mut sink = InputConfig::default();
        sink.multiline = true;
        sink.caret_hidden = true;
        mounter.apply(MountBatch {
            items: vec![
                MountItem::Create {
                    id: fresh,
                    kind: ViewKind::Input,
                },
                MountItem::Insert {
                    parent: nsh_core::ROOT_ID,
                    child: fresh,
                    before: None,
                },
                MountItem::ViewProps {
                    id: fresh,
                    props: Box::new(fresh_props),
                },
                MountItem::Input {
                    id: fresh,
                    config: Box::new(sink),
                },
            ],
        });
        let Some(super::Slot {
            native: Native::Input(input),
            ..
        }) = mounter.slot(fresh)
        else {
            panic!("expected Native::Input");
        };
        let fresh_view = input.editor_view().retain();
        assert!(fresh_view.downcast_ref::<UITextView>().is_some());
        assert_eq!(value(&fresh_view).as_deref(), Some("Hello wörld"));
        // A backward selection, as a range.
        assert_eq!(selected(&fresh_view), NSRange::new(3, 4));
        assert!(responder(&fresh_view).is_some());

        drop(mounter);
        drop(engine);
        if let Ok(bound) = std::sync::Arc::try_unwrap(shared) {
            let _ = bound.into_inner(mtm);
        }
    }

    /// VoiceOver reads an input's description, hint and `invalid` state
    /// after its name and value (`accessibilityHint`), in the language the
    /// app's text shows in; none of it goes in the value.
    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn an_input_answers_accessibility_with_its_description_hint_and_invalid() {
        use dispatch2::MainThreadBound;
        use nsh_core::{InputConfig, MountBatch, ViewProps, prelude::*};
        use objc2::msg_send;
        use objc2_foundation::NSString;
        use objc2_ui_kit::UITextView;

        struct NoopSink;
        impl nsh_engine::MountSink for NoopSink {
            fn submit(&self, _batch: MountBatch) {}
        }

        #[component]
        fn EmptyApp() -> impl IntoElement {
            view()
        }

        // SAFETY: as in the tests above, all on this thread, no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let engine = nsh_engine::Engine::start(
            nsh_engine::EngineConfig::new(
                nsh_engine::App::Rust(nsh_engine::Root::of::<EmptyApp>()),
            ),
            crate::text::CoreTextEngine::default,
            NoopSink,
        )
        .expect("engine starts");
        let shared = SharedMounter::new(MainThreadBound::new(RefCell::new(None), mtm));
        let mut mounter = Mounter::new(
            mtm,
            UIView::new(mtm),
            &engine,
            shared.clone(),
            None,
            std::sync::Arc::new(nsh_engine::Access::default()),
            crate::component::Components::default(),
        );

        let props = |id, description: Option<&str>, hint: Option<&str>, invalid, required| {
            let mut props = ViewProps::default();
            props.accessibility.description = description.map(Into::into);
            props.accessibility.hint = hint.map(Into::into);
            props.accessibility.state.invalid = invalid;
            props.accessibility.state.required = required;
            MountItem::ViewProps {
                id,
                props: Box::new(props),
            }
        };
        // The hint VoiceOver reads, the (empty) value staying free of it.
        let read = |mounter: &Mounter, id| -> Option<String> {
            let Some(super::Slot {
                native: Native::Input(input),
                ..
            }) = mounter.slot(id)
            else {
                panic!("expected Native::Input");
            };
            let view = input.editor_view();
            // SAFETY: UIAccessibility's getter.
            let value: Option<Retained<NSString>> = unsafe { msg_send![view, accessibilityValue] };
            assert_eq!(value.map(|s| s.to_string()).unwrap_or_default(), "");
            // SAFETY: UIAccessibility's getter.
            let hint: Option<Retained<NSString>> = unsafe { msg_send![view, accessibilityHint] };
            hint.map(|s| s.to_string())
        };

        for (id, multiline) in [(10, false), (11, true)] {
            let mut config = InputConfig::default();
            config.multiline = multiline;
            // The props come before the configuration, which swaps the
            // single-line field for a text view: they carry over to it.
            mounter.apply(MountBatch {
                items: vec![
                    MountItem::Create {
                        id,
                        kind: ViewKind::Input,
                    },
                    MountItem::Insert {
                        parent: nsh_core::ROOT_ID,
                        child: id,
                        before: None,
                    },
                    props(
                        id,
                        Some("Enter an email."),
                        Some("Work address"),
                        true,
                        false,
                    ),
                    MountItem::Input {
                        id,
                        config: Box::new(config.clone()),
                    },
                ],
            });
            let Some(super::Slot {
                native: Native::Input(input),
                ..
            }) = mounter.slot(id)
            else {
                panic!("expected Native::Input");
            };
            assert_eq!(
                input.editor_view().downcast_ref::<UITextView>().is_some(),
                multiline
            );

            assert_eq!(
                read(&mounter, id).as_deref(),
                Some("invalid data. Enter an email. Work address")
            );

            // Read as VoiceOver asks: the words follow the app's language.
            mounter
                .target
                .set_text_locale(nsh_core::platform::Locale::parse("zh-Hans").unwrap());
            assert_eq!(
                read(&mounter, id).as_deref(),
                Some("数据无效. Enter an email. Work address")
            );
            mounter
                .target
                .set_text_locale(nsh_core::platform::Locale::parse("en").unwrap());

            // The other kind of editor takes the hint over, both ways.
            config.multiline = !multiline;
            mounter.apply(MountBatch {
                items: vec![MountItem::Input {
                    id,
                    config: Box::new(config),
                }],
            });
            let Some(super::Slot {
                native: Native::Input(input),
                ..
            }) = mounter.slot(id)
            else {
                panic!("expected Native::Input");
            };
            assert_eq!(
                input.editor_view().downcast_ref::<UITextView>().is_some(),
                !multiline
            );
            assert_eq!(
                read(&mounter, id).as_deref(),
                Some("invalid data. Enter an email. Work address")
            );

            mounter.apply(MountBatch {
                items: vec![props(
                    id,
                    Some("Enter an email."),
                    Some("Work address"),
                    true,
                    true,
                )],
            });
            assert_eq!(
                read(&mounter, id).as_deref(),
                Some("invalid data, required. Enter an email. Work address")
            );
            mounter.apply(MountBatch {
                items: vec![props(id, None, Some("Work address"), false, true)],
            });
            assert_eq!(
                read(&mounter, id).as_deref(),
                Some("required. Work address")
            );
            mounter.apply(MountBatch {
                items: vec![props(id, None, Some("Work address"), false, false)],
            });
            assert_eq!(read(&mounter, id).as_deref(), Some("Work address"));
            mounter.apply(MountBatch {
                items: vec![props(id, None, None, false, false)],
            });
            assert_eq!(read(&mounter, id), None);
        }

        drop(mounter);
        drop(engine);
        if let Ok(bound) = std::sync::Arc::try_unwrap(shared) {
            let _ = bound.into_inner(mtm);
        }
    }

    /// Node ids only grow, so the views a screen replaces take ever higher
    /// ids. The table keeps about the views alive, not a slot for every id
    /// up to the highest one made.
    #[test]
    fn the_view_table_follows_the_views_alive_not_every_id_made() {
        use dispatch2::MainThreadBound;
        use nsh_core::{MountBatch, prelude::*};

        struct NoopSink;
        impl nsh_engine::MountSink for NoopSink {
            fn submit(&self, _batch: MountBatch) {}
        }

        #[component]
        fn EmptyApp() -> impl IntoElement {
            view()
        }

        // SAFETY: the root, mounter and views are made, used and dropped on
        // this test thread alone, never in a UIWindow.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let engine = nsh_engine::Engine::start(
            nsh_engine::EngineConfig::new(
                nsh_engine::App::Rust(nsh_engine::Root::of::<EmptyApp>()),
            ),
            crate::text::CoreTextEngine::default,
            NoopSink,
        )
        .expect("engine starts");
        let shared = SharedMounter::new(MainThreadBound::new(RefCell::new(None), mtm));
        let mut mounter = Mounter::new(
            mtm,
            UIView::new(mtm),
            &engine,
            shared.clone(),
            None,
            std::sync::Arc::new(nsh_engine::Access::default()),
            crate::component::Components::default(),
        );

        // A row of views replaced again and again, each time with new ids,
        // pages of ids apart as after many views made elsewhere (few views:
        // UIKit off the main thread is slow to make them).
        const ROW: u32 = 3;
        let mut next: NodeId = 2;
        let mut shown: Vec<NodeId> = Vec::new();
        for _ in 0..20 {
            let mut items = Vec::new();
            for id in shown.drain(..) {
                items.push(MountItem::Remove { id });
                items.push(MountItem::Delete { id });
            }
            for _ in 0..ROW {
                items.push(MountItem::Create {
                    id: next,
                    kind: ViewKind::View,
                });
                items.push(MountItem::Insert {
                    parent: nsh_core::ROOT_ID,
                    child: next,
                    before: None,
                });
                shown.push(next);
                next += 2;
            }
            mounter.apply(MountBatch { items });
            next += 8 * nsh_core::id_table::PAGE as NodeId;
        }

        let held = mounter.views.len();
        let pages = mounter.views.pages();
        let found = shown.iter().all(|&id| mounter.slot(id).is_some())
            && mounter.slot(nsh_core::ROOT_ID).is_some();

        // Taken apart before the checks: a `MainThreadBound` dropped off the
        // main thread waits for it, which a failed check would leave waiting.
        drop(mounter);
        drop(engine);
        if let Ok(bound) = std::sync::Arc::try_unwrap(shared) {
            let _ = bound.into_inner(mtm);
        }

        assert_eq!(held, 1 + ROW as usize);
        assert!(pages <= 3, "{pages} pages hold {held} views");
        assert!(found, "a view shown or the root is missing");
    }

    /// The background trim reaches the shaders of a mounter registered as
    /// its app starts, which let go of their canvases; a mounter borrowed
    /// then (mounting while UIKit posts) keeps them, without a panic.
    #[test]
    fn the_background_trim_reaches_the_registered_mounters_shaders() {
        use dispatch2::MainThreadBound;
        use nsh_core::{MountBatch, prelude::*};

        struct NoopSink;
        impl nsh_engine::MountSink for NoopSink {
            fn submit(&self, _batch: MountBatch) {}
        }

        #[component]
        fn EmptyApp() -> impl IntoElement {
            view()
        }

        // SAFETY: the root, mounter and views are made, used and dropped on
        // this test thread alone, never in a UIWindow.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let engine = nsh_engine::Engine::start(
            nsh_engine::EngineConfig::new(
                nsh_engine::App::Rust(nsh_engine::Root::of::<EmptyApp>()),
            ),
            crate::text::CoreTextEngine::default,
            NoopSink,
        )
        .expect("engine starts");
        let shared = SharedMounter::new(MainThreadBound::new(RefCell::new(None), mtm));
        crate::system::observe_mounter(&shared);
        let mut mounter = Mounter::new(
            mtm,
            UIView::new(mtm),
            &engine,
            shared.clone(),
            None,
            std::sync::Arc::new(nsh_engine::Access::default()),
            crate::component::Components::default(),
        );
        let host = UIView::new(mtm);
        mounter.shaders.hold_canvases_for_tests(10, &host);
        *shared.get(mtm).borrow_mut() = Some(mounter);
        let held = || {
            shared
                .get(mtm)
                .borrow()
                .as_ref()
                .map(|m| m.shaders.canvases_for_tests())
        };

        let before = held();
        let borrowed = shared.get(mtm).borrow_mut();
        crate::system::trim_shaders(mtm);
        drop(borrowed);
        let mounting = held();
        crate::system::trim_shaders(mtm);
        let after = held();

        // Taken apart before the checks: a `MainThreadBound` dropped off the
        // main thread waits for it, which a failed check would leave waiting.
        drop(shared.get(mtm).borrow_mut().take());
        drop(engine);
        if let Ok(bound) = std::sync::Arc::try_unwrap(shared) {
            let _ = bound.into_inner(mtm);
        }

        assert_eq!(before, Some(3), "the shared canvas and the view's two");
        assert_eq!(mounting, Some(3), "a borrowed mounter keeps its canvases");
        assert_eq!(after, Some(0));
    }

    /// UIKit has laid out an input the batch created when the batch starts to
    /// animate a frame, whether the animation is of the whole commit (it
    /// leads the batch) or of an element (after the views are made): its
    /// text does not slide in with the animation (nsh#9156).
    #[test]
    fn a_new_input_is_laid_out_before_a_frame_animates() {
        use dispatch2::MainThreadBound;
        use nsh_core::{
            InputConfig, MountBatch,
            geometry::{Bounds, point, size},
            prelude::*,
        };

        struct NoopSink;
        impl nsh_engine::MountSink for NoopSink {
            fn submit(&self, _batch: MountBatch) {}
        }

        #[component]
        fn EmptyApp() -> impl IntoElement {
            view()
        }

        // SAFETY: as in the tests above, all on this thread, no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let engine = nsh_engine::Engine::start(
            nsh_engine::EngineConfig::new(
                nsh_engine::App::Rust(nsh_engine::Root::of::<EmptyApp>()),
            ),
            crate::text::CoreTextEngine::default,
            NoopSink,
        )
        .expect("engine starts");
        let shared = SharedMounter::new(MainThreadBound::new(RefCell::new(None), mtm));
        let mut mounter = Mounter::new(
            mtm,
            UIView::new(mtm),
            &engine,
            shared.clone(),
            None,
            std::sync::Arc::new(nsh_engine::Access::default()),
            crate::component::Components::default(),
        );
        let panel = 10;
        let frame = |id, height: f32| MountItem::Frame {
            id,
            frame: Bounds::new(point(px(0.0), px(0.0)), size(px(300.0), px(height))),
        };
        let create = |id, kind, parent| {
            [
                MountItem::Create { id, kind },
                MountItem::Insert {
                    parent,
                    child: id,
                    before: None,
                },
            ]
        };
        mounter.apply(MountBatch {
            items: create(panel, ViewKind::View, nsh_core::ROOT_ID)
                .into_iter()
                .chain([frame(panel, 40.0)])
                .collect(),
        });
        let animation = |on: bool| {
            MountItem::LayoutAnimation(LayoutAnimation {
                create: None,
                update: on.then(|| LayoutTransition::new(LayoutCurve::Linear, 300.0)),
                delete: None,
            })
        };
        let mut laid_out = |id, whole_commit: bool, animates: bool, height: f32| {
            let mut items = Vec::new();
            if whole_commit {
                items.push(animation(animates));
            }
            items.extend(create(id, ViewKind::Input, panel));
            items.push(MountItem::Input {
                id,
                config: Box::new(InputConfig::default()),
            });
            if !whole_commit {
                items.push(animation(animates));
            }
            items.extend([frame(panel, height), frame(id, 44.0)]);
            mounter.apply(MountBatch { items });
            let view = mounter.ui_view(id).expect("the input");
            let field = view.subviews().firstObject().unwrap_or(view);
            !field.layer().needsLayout()
        };
        let whole_commit = laid_out(20, true, true, 300.0);
        let element = laid_out(21, false, true, 100.0);
        let still = laid_out(22, true, false, 200.0);

        drop(mounter);
        drop(engine);
        if let Ok(bound) = std::sync::Arc::try_unwrap(shared) {
            let _ = bound.into_inner(mtm);
        }
        assert!(whole_commit, "with the animation leading the batch");
        assert!(element, "with an element's animation");
        assert!(!still, "nothing animates: UIKit lays it out when it draws");
    }

    /// What makes room for the keyboard moves on the spring UIKit moves the
    /// keyboard on, from when it started, not on the one UIKit answers the
    /// notified curve with.
    #[test]
    fn what_makes_room_moves_on_the_keyboards_own_spring() {
        // SAFETY: the views live on this test thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let key = ns_string!("position");
        let spring = |mass, stiffness, damping, duration| {
            let spring = CASpringAnimation::animationWithKeyPath(Some(key));
            spring.setMass(mass);
            spring.setStiffness(stiffness);
            spring.setDamping(damping);
            spring.setDuration(duration);
            spring
        };
        let (marker, view) = (UIView::new(mtm), UIView::new(mtm));
        let tree = crate::test_tree::TestTree::new();
        tree.hold(&marker.layer());
        tree.hold(&view.layer());
        let now = objc2_quartz_core::CACurrentMediaTime();
        let motion = KeyboardMotion {
            curve: 7,
            duration: 0.25,
            start: now,
            marker: Some(marker.clone()),
        };
        // The keyboard's animation has no begin time in the transaction it
        // starts with, and one later than the notification after that.
        let keyboard = spring(1.0, 555.0, 47.0, 100.0);
        for begin in [0.0, now + 0.02] {
            keyboard.setBeginTime(begin);
            marker.layer().addAnimation_forKey(&keyboard, Some(key));
            motion.aligned(&view, || {
                // What UIKit answers curve 7 with.
                let asked = spring(3.0, 1000.0, 500.0, 0.5);
                view.layer().addAnimation_forKey(&asked, Some(key));
            });
            // SAFETY: a plain getter.
            let moves = unsafe { view.layer().animationForKey(key) }
                .and_then(|a| a.downcast::<CASpringAnimation>().ok())
                .expect("a spring");
            assert_eq!(
                (moves.mass(), moves.stiffness(), moves.damping()),
                (1.0, 555.0, 47.0)
            );
            assert_eq!((moves.beginTime(), moves.duration()), (begin, 100.0));
        }
    }

    #[test]
    fn a_shrinking_views_spring_does_not_overshoot() {
        let spring = |curve| without_overshoot(LayoutTransition::new(curve, 300.0)).curve;
        assert_eq!(
            spring(LayoutCurve::FittedSpring { damping_ratio: 0.7 }),
            LayoutCurve::FittedSpring { damping_ratio: 1.0 }
        );
        assert_eq!(spring(LayoutCurve::Linear), LayoutCurve::Linear);
    }

    /// Frames follow the surface's resize until its time is over, not after,
    /// and are in place either way. Only what shows has a move.
    #[test]
    fn frames_follow_the_surfaces_resize_until_it_ends() {
        use dispatch2::MainThreadBound;
        use nsh_core::prelude::*;

        struct NoopSink;
        impl nsh_engine::MountSink for NoopSink {
            fn submit(&self, _batch: MountBatch) {}
        }

        #[component]
        fn EmptyApp() -> impl IntoElement {
            view()
        }

        // SAFETY: the root, mounter and views are made, used and dropped on
        // this test thread alone, never in a UIWindow.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let engine = nsh_engine::Engine::start(
            nsh_engine::EngineConfig::new(
                nsh_engine::App::Rust(nsh_engine::Root::of::<EmptyApp>()),
            ),
            crate::text::CoreTextEngine::default,
            NoopSink,
        )
        .expect("engine starts");
        let root = UIView::new(mtm);
        let shared = SharedMounter::new(MainThreadBound::new(RefCell::new(None), mtm));
        let mut mounter = Mounter::new(
            mtm,
            root,
            &engine,
            shared.clone(),
            None,
            std::sync::Arc::new(nsh_engine::Access::default()),
            crate::component::Components::default(),
        );
        let (old, new, list, cell) = (10, 12, 14, 16);
        let (inner, painted, far) = (18, 20, 22);
        let made = |id, kind, parent| {
            [
                MountItem::Create { id, kind },
                MountItem::Insert {
                    parent,
                    child: id,
                    before: None,
                },
            ]
        };
        let frame = |id, x: f32| MountItem::Frame {
            id,
            frame: Bounds::new(point(px(x), px(0.0)), size(px(100.0), px(50.0))),
        };
        let x = |mounter: &Mounter, id| mounter.ui_view(id).expect("mounted").frame().origin.x;
        // The keys of the moves its layer has, and forgets them.
        let moves = |mounter: &Mounter, id| {
            let layer = mounter.ui_view(id).expect("mounted").layer();
            let keys = layer.animationKeys();
            let mut keys: Vec<String> = keys.iter().flatten().map(|key| key.to_string()).collect();
            keys.sort();
            layer.removeAllAnimations();
            keys
        };
        let wide = |id, x: f32| MountItem::Frame {
            id,
            frame: Bounds::new(point(px(x), px(0.0)), size(px(200.0), px(50.0))),
        };
        let paint = |mounter: &Mounter, id| {
            let color = crate::decor::cg_color(nsh_core::color::rgb(0xFF0000).into());
            let view = mounter.ui_view(id).expect("mounted");
            view.layer().setBackgroundColor(color.as_deref());
        };
        let mut items = Vec::new();
        for id in [old, painted, far] {
            items.extend(made(id, ViewKind::View, nsh_core::ROOT_ID));
        }
        items.extend(made(list, ViewKind::Scroll, nsh_core::ROOT_ID));
        items.extend(made(cell, ViewKind::View, list));
        items.extend(made(inner, ViewKind::View, cell));
        items.extend([old, painted, list, cell, inner].map(|id| frame(id, 0.0)));
        items.push(frame(far, 900.0));
        mounter.apply(MountBatch { items });
        paint(&mounter, painted);
        let before = mounter.follows_resize(old);

        // As UIKit's own, longer than any busy machine takes to get here.
        let surface = mounter.ui_view(nsh_core::ROOT_ID).expect("root").layer();
        let turn = |key: &str, duration: f64, begin: f64| {
            let animation = CABasicAnimation::animationWithKeyPath(Some(ns_string!("bounds.size")));
            animation.setDuration(duration);
            animation.setBeginTime(begin);
            surface.addAnimation_forKey(&animation, Some(&NSString::from_str(key)));
        };
        let now = objc2_quartz_core::CACurrentMediaTime();
        turn("bounds.size", 100.0, now - 1.0);
        mounter.resizes(CGSize::new(400.0, 800.0));
        let mut items = made(new, ViewKind::View, nsh_core::ROOT_ID).to_vec();
        items.extend([old, new, painted].map(|id| frame(id, 300.0)));
        items.extend([frame(cell, 300.0), frame(inner, 300.0), frame(far, 1200.0)]);
        mounter.apply(MountBatch { items });
        let follows = [old, list, cell, inner].map(|id| mounter.follows_resize(id));
        let moved = [old, new, painted, cell, inner, far].map(|id| moves(&mounter, id));
        // Turned back before that ended: the newer one counts.
        turn("bounds.size-2", 200.0, now);
        mounter.resizes(CGSize::new(400.0, 800.0));
        // The keyboard pans the surface meanwhile, which is no resize.
        turn("bounds.origin", 300.0, now + 1.0);
        // The left edge of both stays.
        let items = vec![wide(old, 300.0), wide(painted, 300.0)];
        mounter.apply(MountBatch { items });
        let timing = {
            let layer = mounter.ui_view(painted).expect("mounted").layer();
            // SAFETY: a plain getter.
            unsafe { layer.animationForKey(ns_string!("bounds.size.surface2")) }
                .map(|a| (a.duration(), a.beginTime()))
        };
        let resized = [old, painted].map(|id| moves(&mounter, id));
        let during = (x(&mounter, old), x(&mounter, new));

        surface.removeAllAnimations();
        mounter.apply(MountBatch {
            items: vec![frame(old, 0.0)],
        });
        let ended = !mounter.follows_resize(old);
        let after = x(&mounter, old);

        // Taken apart before the checks: a `MainThreadBound` dropped off the
        // main thread waits for it, which a failed check would leave waiting.
        drop(mounter);
        drop(engine);
        if let Ok(bound) = std::sync::Arc::try_unwrap(shared) {
            let _ = bound.into_inner(mtm);
        }

        assert!(!before, "nothing resizes the surface yet");
        assert_eq!(follows, [true, true, false, false], "a list's cells do not");
        let position = vec!["position.surface1".to_string()];
        assert_eq!(moved[0], position, "a view that shows");
        assert_eq!(moved[2], position, "a view that shows");
        assert!(moved[1].is_empty(), "a new view is in its place");
        assert!(moved[3].is_empty() && moved[4].is_empty(), "in a list");
        assert!(moved[5].is_empty(), "nobody sees it");
        assert!(resized[0].is_empty(), "nothing shows its size");
        assert_eq!(resized[1], ["bounds.size.surface2", "position.surface2"]);
        assert_eq!(timing, Some((200.0, now)), "as the surface's newest");
        assert_eq!(during, (300.0, 300.0));
        assert!(ended, "the first batch after its time does");
        assert_eq!(after, 0.0);
    }

    /// A page the app takes out of a stack shows with what is in it, and in
    /// the bar, until UIKit has moved it out, although Rust deletes all of it
    /// in that batch.
    #[test]
    fn a_removed_page_keeps_its_content_until_it_has_left() {
        use dispatch2::MainThreadBound;
        use nsh_core::prelude::*;

        struct NoopSink;
        impl nsh_engine::MountSink for NoopSink {
            fn submit(&self, _batch: MountBatch) {}
        }

        #[component]
        fn EmptyApp() -> impl IntoElement {
            view()
        }

        // SAFETY: the root, mounter and views are made, used and dropped on
        // this test thread alone, never in a UIWindow.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let engine = nsh_engine::Engine::start(
            nsh_engine::EngineConfig::new(
                nsh_engine::App::Rust(nsh_engine::Root::of::<EmptyApp>()),
            ),
            crate::text::CoreTextEngine::default,
            NoopSink,
        )
        .expect("engine starts");
        let root = UIView::new(mtm);
        let shared = SharedMounter::new(MainThreadBound::new(RefCell::new(None), mtm));
        let mut mounter = Mounter::new(
            mtm,
            root.clone(),
            &engine,
            shared.clone(),
            None,
            std::sync::Arc::new(nsh_engine::Access::default()),
            crate::component::Components::default(),
        );
        // The page of a stack whose view is never loaded: UIKit does that on
        // the main thread alone.
        let (stack, page, card, item) = (10, 12, 14, 16);
        let create = |id, kind| MountItem::Create { id, kind };
        let insert = |parent, child| MountItem::Insert {
            parent,
            child,
            before: None,
        };
        mounter.apply(MountBatch {
            items: vec![
                create(page, ViewKind::Screen),
                create(card, ViewKind::View),
                create(item, ViewKind::HeaderItem),
                insert(page, card),
            ],
        });
        let ui = |id: NodeId| mounter.ui_view(id).expect("mounted");
        let (view, inner, button) = (ui(page), ui(card), ui(item));
        let bar = UIView::new(mtm);
        bar.addSubview(&button);
        mounter.hosts.insert(page, stack);
        mounter.hosts.insert(item, page);
        let nav = crate::navigation::NavController::new(mtm, stack, shared.clone());
        let leaving = mounter.leaving_page(page, stack, nav);
        mounter.leaving.extend(leaving);

        // As Rust releases it: what is in it first.
        for id in [card, item, page] {
            mounter.apply_item(MountItem::Delete { id }, &Default::default(), None);
        }
        for id in [card, item, page] {
            assert!(mounter.ui_view(id).is_none());
        }
        assert!(
            !mounter.hosts.contains_key(&page),
            "its stack is without it"
        );
        assert!(inner.superview().is_some(), "it keeps its content");
        assert!(button.superview().is_some(), "and what it has in the bar");
        assert!(!view.isUserInteractionEnabled(), "touches do not reach it");
        // No transition moves it.
        mounter.finish_navigation();
        assert!(inner.superview().is_none(), "gone once the page has left");
        assert!(button.superview().is_none());
        assert!(mounter.leaving.is_empty());
    }

    /// A view removed under a layout animation with a `delete` phase stays,
    /// with what is in it, until the animation ends, although the core
    /// deletes the subtree in the batch that removes it. Nothing reaches it
    /// meanwhile.
    #[test]
    fn a_removed_view_shows_until_its_animation_ends_though_deleted() {
        use dispatch2::MainThreadBound;
        use nsh_core::prelude::*;

        struct NoopSink;
        impl nsh_engine::MountSink for NoopSink {
            fn submit(&self, _batch: MountBatch) {}
        }

        #[component]
        fn EmptyApp() -> impl IntoElement {
            view()
        }

        // SAFETY: the root, mounter and views are made, used and dropped on
        // this test thread alone, never in a UIWindow.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let engine = nsh_engine::Engine::start(
            nsh_engine::EngineConfig::new(
                nsh_engine::App::Rust(nsh_engine::Root::of::<EmptyApp>()),
            ),
            crate::text::CoreTextEngine::default,
            NoopSink,
        )
        .expect("engine starts");
        let root = UIView::new(mtm);
        let shared = SharedMounter::new(MainThreadBound::new(RefCell::new(None), mtm));
        let mut mounter = Mounter::new(
            mtm,
            root.clone(),
            &engine,
            shared.clone(),
            None,
            std::sync::Arc::new(nsh_engine::Access::default()),
            crate::component::Components::default(),
        );
        let fade = LayoutAnimation {
            create: None,
            update: None,
            delete: Some(LayoutTransition {
                curve: LayoutCurve::Linear,
                property: LayoutProperty::Opacity,
                duration_ms: 300.0,
                delay_ms: 0.0,
            }),
        };
        let mount = |card: NodeId, kind: ViewKind| {
            vec![
                MountItem::Create {
                    id: card,
                    kind: ViewKind::View,
                },
                MountItem::Create { id: card + 2, kind },
                MountItem::Insert {
                    parent: card,
                    child: card + 2,
                    before: None,
                },
                MountItem::Insert {
                    parent: nsh_core::ROOT_ID,
                    child: card,
                    before: None,
                },
            ]
        };
        let ui = |m: &Mounter, id: NodeId| m.ui_view(id).expect("mounted");

        // Whichever the core deletes first.
        for (run, card, kind, child_first) in [
            (1, 10, ViewKind::Text, false),
            (2, 20, ViewKind::Input, true),
        ] {
            let child = card + 2;
            mounter.apply(MountBatch {
                items: mount(card, kind),
            });
            let (view, inner) = (ui(&mounter, card), ui(&mounter, child));
            let mut deleted = [card, child];
            if child_first {
                deleted.reverse();
            }
            let mut items = vec![
                MountItem::LayoutAnimation(fade),
                MountItem::Remove { id: card },
            ];
            items.extend(deleted.map(|id| MountItem::Delete { id }));
            mounter.apply(MountBatch { items });
            assert!(mounter.ui_view(card).is_none() && mounter.ui_view(child).is_none());
            assert!(view.superview().is_some(), "the card still shows");
            assert!(inner.superview().is_some(), "with what is in it");
            assert!(
                !view.isUserInteractionEnabled(),
                "touches go to what is below"
            );
            assert!(view.accessibilityElementsHidden(mtm), "VoiceOver skips it");
            assert!(
                view.downcast_ref::<NshView>()
                    .unwrap()
                    .accessibility_disabled(),
                "and Tab"
            );
            mounter.disappeared(run);
            assert!(view.superview().is_none(), "gone once it has faded");
            assert!(inner.superview().is_none(), "and so is its content");
        }

        // Back before the end, its content deleted meanwhile.
        mounter.apply(MountBatch {
            items: mount(30, ViewKind::Text),
        });
        let (view, inner) = (ui(&mounter, 30), ui(&mounter, 32));
        mounter.apply(MountBatch {
            items: vec![
                MountItem::LayoutAnimation(fade),
                MountItem::Remove { id: 30 },
                MountItem::Delete { id: 32 },
            ],
        });
        assert!(inner.superview().is_some());
        mounter.apply(MountBatch {
            items: vec![MountItem::Insert {
                parent: nsh_core::ROOT_ID,
                child: 30,
                before: None,
            }],
        });
        mounter.disappeared(3);
        assert!(
            view.superview().is_some(),
            "the end of the old removal leaves it"
        );
        assert!(view.isUserInteractionEnabled() && view.alpha() == 1.0);
        assert!(
            inner.superview().is_none(),
            "what was deleted does not come back"
        );

        // Without a layout animation both go at once.
        mounter.apply(MountBatch {
            items: vec![MountItem::Remove { id: 30 }, MountItem::Delete { id: 30 }],
        });
        assert!(view.superview().is_none());

        drop(mounter);
        drop(engine);
        if let Ok(bound) = std::sync::Arc::try_unwrap(shared) {
            let _ = bound.into_inner(mtm);
        }
    }

    /// What UIKit still has to run of a view's frame goes on as moves of the
    /// center of the view that takes its place: with the same timing, at the
    /// rate the core gives, a change of size as far as it moves the origin.
    #[test]
    fn a_running_frame_goes_on_as_moves_of_another_center() {
        use objc2_quartz_core::CASpringAnimation;

        let spring = |key: &str, from: &NSValue, to: &NSValue, additive: bool| {
            let a = CASpringAnimation::animationWithKeyPath(Some(&NSString::from_str(key)));
            a.setStiffness(380.0);
            a.setDamping(39.0);
            a.setDuration(a.settlingDuration());
            a.setAdditive(additive);
            // As a property animator's are.
            a.setRemovedOnCompletion(false);
            // SAFETY: the types `key` takes.
            unsafe {
                a.setFromValue(Some(from));
                a.setToValue(Some(to));
            }
            a
        };
        let at = |x: CGFloat, y: CGFloat| NSValue::new(CGPoint::new(x, y));
        let sized = |w: CGFloat, h: CGFloat| NSValue::new(CGSize::new(w, h));
        let layer = CALayer::new();
        let tree = crate::test_tree::TestTree::new();
        tree.hold(&layer);
        let add = |a: &CASpringAnimation, key: &str| {
            layer.addAnimation_forKey(a, Some(&NSString::from_str(key)));
        };
        let carried = |rates: [f32; 4]| {
            let by = nsh_core::FrameCarry { side: None, rates };
            center_moves(&layer, &by).map(|moves| {
                moves
                    .iter()
                    .map(|a| {
                        assert_eq!(
                            a.keyPath().map(|k| k.to_string()).as_deref(),
                            Some("position")
                        );
                        assert!(a.isAdditive());
                        assert!(a.isRemovedOnCompletion(), "nothing else removes it");
                        let a = a.downcast_ref::<CASpringAnimation>().expect("a spring");
                        assert_eq!((a.stiffness(), a.damping()), (380.0, 39.0));
                        (
                            pair(&a.fromValue().expect("from")).expect("a point"),
                            pair(&a.toValue().expect("to")).expect("a point"),
                        )
                    })
                    .collect::<Vec<_>>()
            })
        };

        assert_eq!(carried([1.0; 4]), None, "nothing runs");
        add(
            &spring("position", &at(-300.0, 20.0), &at(0.0, 0.0), true),
            "position",
        );
        add(
            &spring("bounds.size", &sized(-100.0, 40.0), &sized(0.0, 0.0), true),
            "bounds.size",
        );
        // Of the same element: its center moves as the old one's.
        assert_eq!(carried([0.5; 4]), Some(vec![([-150.0, 10.0], [0.0, 0.0])]));
        // Of a view around it, taken off: as that one's origin moves.
        assert_eq!(
            carried([-1.0, -1.0, 0.0, 0.0]),
            Some(vec![
                ([300.0, -20.0], [0.0, 0.0]),
                ([-50.0, 20.0], [0.0, 0.0])
            ])
        );
        // One that sets the place itself says nothing about what is left.
        add(
            &spring("position", &at(1.0, 1.0), &at(9.0, 9.0), false),
            "other",
        );
        assert_eq!(carried([1.0; 4]), None);
    }

    /// Active custom context menu previews refresh when text changes, when
    /// their size changes (updating `preferredContentSize`), and when an async
    /// image finishes loading (skipping fade-in so the snapshot is opaque),
    /// and stop refreshing as soon as dismissal starts or the controller is
    /// released.
    #[test]
    #[ignore = "requires a UIKit main-thread harness"]
    fn context_menu_preview_refreshes_on_text_size_image_and_stops_on_dismiss() {
        use std::sync::Arc;

        use dispatch2::MainThreadBound;
        use nsh_core::{
            AttributedText, Bounds, ImageOptions, ImageSource, MountBatch, ResizeMode,
            ResolvedTextStyle, Size, TextEngine, platform::CONTEXT_MENU_COMPONENT, prelude::*,
        };
        use objc2::msg_send;
        use objc2_ui_kit::UIWindow;

        struct NoopSink;
        impl nsh_engine::MountSink for NoopSink {
            fn submit(&self, _batch: MountBatch) {}
        }

        #[component]
        fn EmptyApp() -> impl IntoElement {
            view()
        }

        let mtm = MainThreadMarker::new().expect(
            "UIKit views need the main thread: run this test from a UIKit main-thread harness, not a plain `cargo test` thread",
        );

        let engine = nsh_engine::Engine::start(
            nsh_engine::EngineConfig::new(
                nsh_engine::App::Rust(nsh_engine::Root::of::<EmptyApp>()),
            ),
            crate::text::CoreTextEngine::default,
            NoopSink,
        )
        .expect("engine starts");
        #[allow(deprecated)]
        let window = UIWindow::initWithFrame(
            UIWindow::alloc(mtm),
            CGRect::new(CGPoint::ZERO, CGSize::new(390.0, 844.0)),
        );
        let root = UIView::initWithFrame(
            UIView::alloc(mtm),
            CGRect::new(CGPoint::ZERO, CGSize::new(390.0, 844.0)),
        );
        window.addSubview(&root);
        struct RingComponent {
            view: Retained<UIView>,
            progress: std::rc::Rc<std::cell::Cell<f64>>,
        }
        impl crate::component::NativeComponent for RingComponent {
            fn view(&self) -> &UIView {
                &self.view
            }
            fn set_prop(&mut self, _name: &str, _value: Option<&nsh_core::JsonValue>) {}
            fn set_animated_number(&mut self, name: &str, value: f64) {
                if name == "progress" {
                    self.progress.set(value);
                }
            }
        }
        let ring_progress = std::rc::Rc::new(std::cell::Cell::new(0.0));
        let components = crate::component::Components::default();
        {
            let ring_progress = ring_progress.clone();
            components.register(
                "test/ring",
                std::rc::Rc::new(move |_| {
                    let mtm = MainThreadMarker::new().expect("main thread");
                    Box::new(RingComponent {
                        view: UIView::new(mtm),
                        progress: ring_progress.clone(),
                    })
                }),
            );
        }
        let shared = SharedMounter::new(MainThreadBound::new(RefCell::new(None), mtm));
        let mut mounter = Mounter::new(
            mtm,
            root,
            &engine,
            shared,
            None,
            Arc::new(nsh_engine::Access::default()),
            components,
        );

        let (wrapper_id, component_id, holder_id, preview_id, text_id, image_id, outside_id) =
            (10, 11, 12, 13, 14, 15, 16);
        let bounds = |w: f32, h: f32| {
            Bounds::new(
                nsh_core::geometry::point(px(0.0), px(0.0)),
                Size::new(px(w), px(h)),
            )
        };
        let text_engine = crate::text::CoreTextEngine::default();
        let text_item = |label: &str| {
            let mut text = AttributedText::default();
            text.push(label, ResolvedTextStyle::default());
            let prepared = text_engine.prepare(&text);
            let layout = text_engine.layout(&prepared, Size::new(px(180.0), px(20.0)));
            MountItem::Text {
                id: text_id,
                text: Arc::new(text),
                layout,
                content: bounds(180.0, 20.0),
            }
        };

        mounter.apply(MountBatch {
            items: vec![
                MountItem::Create {
                    id: wrapper_id,
                    kind: ViewKind::View,
                },
                MountItem::Create {
                    id: component_id,
                    kind: ViewKind::Native,
                },
                MountItem::Create {
                    id: holder_id,
                    kind: ViewKind::View,
                },
                MountItem::Create {
                    id: preview_id,
                    kind: ViewKind::View,
                },
                MountItem::Create {
                    id: text_id,
                    kind: ViewKind::Text,
                },
                MountItem::Create {
                    id: image_id,
                    kind: ViewKind::Image,
                },
                MountItem::Create {
                    id: outside_id,
                    kind: ViewKind::View,
                },
                MountItem::Insert {
                    parent: nsh_core::ROOT_ID,
                    child: wrapper_id,
                    before: None,
                },
                MountItem::Insert {
                    parent: wrapper_id,
                    child: component_id,
                    before: None,
                },
                MountItem::Insert {
                    parent: wrapper_id,
                    child: holder_id,
                    before: None,
                },
                MountItem::Insert {
                    parent: holder_id,
                    child: preview_id,
                    before: None,
                },
                MountItem::Insert {
                    parent: preview_id,
                    child: text_id,
                    before: None,
                },
                MountItem::Insert {
                    parent: preview_id,
                    child: image_id,
                    before: None,
                },
                MountItem::Insert {
                    parent: nsh_core::ROOT_ID,
                    child: outside_id,
                    before: None,
                },
                MountItem::Component {
                    id: component_id,
                    name: CONTEXT_MENU_COMPONENT.into(),
                },
                MountItem::Frame {
                    id: preview_id,
                    frame: bounds(200.0, 80.0),
                },
                MountItem::Frame {
                    id: text_id,
                    frame: bounds(180.0, 20.0),
                },
                MountItem::Frame {
                    id: image_id,
                    frame: bounds(40.0, 40.0),
                },
                MountItem::Frame {
                    id: outside_id,
                    frame: bounds(100.0, 40.0),
                },
                text_item("Loading..."),
            ],
        });

        let container = mounter
            .slot(component_id)
            .expect("component slot")
            .native
            .view()
            .retain();
        let controller = crate::system_context_menu::test_build_preview(&container, mtm)
            .expect("preview controller built");
        assert!(crate::system_context_menu::has_active_preview());
        assert_eq!(controller.preferredContentSize(), CGSize::new(200.0, 80.0));
        let image_view = controller.view().expect("controller image view");
        let current_image = || -> Option<Retained<objc2_ui_kit::UIImage>> {
            // SAFETY: `image_view` is a UIImageView owned by `controller`.
            unsafe { msg_send![&*image_view, image] }
        };
        let initial_image = current_image().expect("initial snapshot image");

        // 1. Changes outside the preview holder do not mark the preview dirty.
        mounter.apply(MountBatch {
            items: vec![MountItem::Frame {
                id: outside_id,
                frame: bounds(120.0, 40.0),
            }],
        });
        let (dirty, queued, g1) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        assert!(!dirty && !queued);

        // 2. Text change inside the preview queues a refresh and swaps the snapshot image.
        mounter.apply(MountBatch {
            items: vec![text_item("Loaded details")],
        });
        let (dirty, queued, g_text) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        assert!(dirty && queued && g_text == g1);
        crate::system_context_menu::test_refresh_now(&container, g_text);
        let after_text = current_image().expect("refreshed text snapshot");
        assert!(!std::ptr::eq(&*initial_image, &*after_text));
        assert_eq!(controller.preferredContentSize(), CGSize::new(200.0, 80.0));

        // 3. Size change updates preferredContentSize and snapshots at the new dimensions.
        mounter.apply(MountBatch {
            items: vec![MountItem::Frame {
                id: preview_id,
                frame: bounds(240.0, 160.0),
            }],
        });
        let (dirty, queued, g_size) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        assert!(dirty && queued && g_size == g1);
        crate::system_context_menu::test_refresh_now(&container, g_size);
        let after_size = current_image().expect("resized snapshot");
        assert!(!std::ptr::eq(&*after_text, &*after_size));
        assert_eq!(controller.preferredContentSize(), CGSize::new(240.0, 160.0));
        // SAFETY: plain getter on a valid UIImage.
        assert_eq!(unsafe { after_size.size() }, CGSize::new(240.0, 160.0));

        // 4. Async image load inside the preview skips fade-in and refreshes the snapshot.
        let options = ImageOptions {
            fade_ms: Some(250.0),
            ..Default::default()
        };
        mounter.apply(MountBatch {
            items: vec![MountItem::Image {
                id: image_id,
                source: Some(ImageSource {
                    uri: "test://preview.png".into(),
                    size: None,
                    scales: Default::default(),
                    data: None,
                }),
                resize_mode: ResizeMode::Cover,
                options,
            }],
        });
        let (_, queued_before_decode, g_img_req) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        if queued_before_decode {
            crate::system_context_menu::test_refresh_now(&container, g_img_req);
        }
        let key = mounter
            .slot(image_id)
            .and_then(|s| s.image_key.clone())
            .expect("pending image key");
        let req_id = mounter
            .images
            .inflight_id(&key)
            .expect("inflight request id");
        let decoded = crate::image::DecodedImage::from_test_image(after_size.clone(), 40, 40);
        mounter.image_loaded(req_id, &key, Ok(decoded));
        let (dirty, queued, g_loaded) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        assert!(dirty && queued && g_loaded == g1);
        // Verify no fade CATransition was attached to the preview image layer.
        let img_layer = mounter.slot(image_id).unwrap().native.view().layer();
        let has_fade = |layer: &CALayer| -> bool {
            let key = objc2_foundation::ns_string!("fade");
            // SAFETY: querying Core Animation layer state on the main thread.
            unsafe {
                if layer.animationForKey(key).is_some() {
                    return true;
                }
                layer.sublayers().is_some_and(|list| {
                    list.iter().any(|child| {
                        child.animationForKey(key).is_some()
                            || child
                                .sublayers()
                                .is_some_and(|g| g.iter().any(|l| l.animationForKey(key).is_some()))
                    })
                })
            }
        };
        assert!(
            !has_fade(&img_layer),
            "fade animation must be skipped inside active preview"
        );
        crate::system_context_menu::test_refresh_now(&container, g_loaded);
        let after_image = current_image().expect("snapshot after image load");
        assert!(!std::ptr::eq(&*after_size, &*after_image));

        // 4b. Same-view Animated.loop + finite Animated.timing, scroll+unrelated batch isolation,
        // and diffClamp({ snap: true }) settling via drivers_epoch.
        let both_id: NodeId = 105;
        let snap_id: NodeId = 106;
        let scroll_id: NodeId = 107;
        let mut translate_y_transform = nsh_core::Transform::IDENTITY;
        translate_y_transform.push(nsh_core::TransformKind::TranslateY, 0.0);
        let translate_y_style = ViewStyle {
            transform: translate_y_transform,
            ..ViewStyle::default()
        };
        mounter.apply(MountBatch {
            items: vec![
                MountItem::Create {
                    id: both_id,
                    kind: ViewKind::View,
                },
                MountItem::Frame {
                    id: both_id,
                    frame: bounds(40.0, 20.0),
                },
                MountItem::Insert {
                    parent: preview_id,
                    child: both_id,
                    before: None,
                },
                MountItem::Create {
                    id: snap_id,
                    kind: ViewKind::View,
                },
                MountItem::Frame {
                    id: snap_id,
                    frame: bounds(40.0, 20.0),
                },
                MountItem::Insert {
                    parent: preview_id,
                    child: snap_id,
                    before: None,
                },
                MountItem::Create {
                    id: scroll_id,
                    kind: ViewKind::Scroll,
                },
                MountItem::Frame {
                    id: scroll_id,
                    frame: bounds(80.0, 40.0),
                },
                MountItem::Insert {
                    parent: nsh_core::ROOT_ID,
                    child: scroll_id,
                    before: None,
                },
                MountItem::Animation(nsh_core::animation::AnimationOp::CreateValue {
                    node: 1,
                    value: 0.2,
                }),
                MountItem::Animation(nsh_core::animation::AnimationOp::CreateValue {
                    node: 2,
                    value: 0.0,
                }),
                MountItem::Animation(nsh_core::animation::AnimationOp::CreateValue {
                    node: 3,
                    value: 0.0,
                }),
                MountItem::Animation(nsh_core::animation::AnimationOp::CreateDiffClamp {
                    node: 4,
                    input: 3,
                    min: nsh_core::animation::Operand::Const(0.0),
                    max: nsh_core::animation::Operand::Const(100.0),
                    snap: true,
                }),
                MountItem::ViewStyle {
                    id: both_id,
                    style: Box::new(translate_y_style.clone()),
                },
                MountItem::ViewStyle {
                    id: snap_id,
                    style: Box::new(translate_y_style),
                },
                MountItem::AnimationBindings {
                    id: both_id,
                    bindings: vec![
                        (nsh_core::animation::AnimationProp::Opacity, 1),
                        (nsh_core::animation::AnimationProp::Transform(0), 2),
                    ],
                },
                MountItem::AnimationBindings {
                    id: snap_id,
                    bindings: vec![(nsh_core::animation::AnimationProp::Transform(0), 4)],
                },
                MountItem::ScrollConfig {
                    id: scroll_id,
                    horizontal: false,
                    scrollbar_visible: true,
                    replaced: false,
                    scroll_value: Some(3),
                    pull_value: None,
                    keyboard_dismiss: Default::default(),
                    mirrored: false,
                },
                MountItem::Animation(nsh_core::animation::AnimationOp::StartComposite {
                    animation: 10,
                    key: 1,
                    spec: nsh_core::animation::Composite::Loop {
                        child: Box::new(nsh_core::animation::Composite::Run {
                            node: 1,
                            driver: nsh_core::animation::Driver::Timing {
                                to: 1.0,
                                duration_ms: 400.0,
                                easing: nsh_core::animation::Easing::Linear,
                                delay_ms: 0.0,
                                frame_rate: None,
                            },
                        }),
                        iterations: None,
                        reset: true,
                    },
                }),
                MountItem::Animation(nsh_core::animation::AnimationOp::Start {
                    node: 2,
                    animation: 20,
                    driver: nsh_core::animation::Driver::Timing {
                        to: 12.0,
                        duration_ms: 200.0,
                        easing: nsh_core::animation::Easing::Linear,
                        delay_ms: 0.0,
                        frame_rate: None,
                    },
                }),
            ],
        });
        let (_, queued_anim_mount, g_anim_mount) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        if queued_anim_mount {
            crate::system_context_menu::test_refresh_now(&container, g_anim_mount);
        }
        let tick_anim = |mounter: &mut Mounter, now: f64| {
            if mounter.animator.tick_at(now) {
                mounter.apply_animations(AnimSource::Tick);
            }
            mounter.report_finished();
            mounter.check_preview_anim_epoch();
        };
        tick_anim(&mut mounter, 0.0);
        tick_anim(&mut mounter, 1.0 / 60.0);
        tick_anim(&mut mounter, 0.10);
        let (dirty, queued, _) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        assert!(
            !dirty && !queued,
            "running animations must not snapshot every frame"
        );
        // Finite translateY completes at 0.25s: refreshes once even though opacity loop stays on same view.
        tick_anim(&mut mounter, 0.25);
        let (dirty, queued, g_settled) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        assert!(
            dirty && queued,
            "settled finite animation on same view must refresh once"
        );
        crate::system_context_menu::test_refresh_now(&container, g_settled);
        // Endless loop continues with zero snapshots.
        tick_anim(&mut mounter, 0.45);
        tick_anim(&mut mounter, 0.65);
        let (dirty, queued, _) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        assert!(
            !dirty && !queued,
            "endless Animated.loop must not queue snapshots"
        );
        // Interactive scrolling outside the preview + unrelated mount batch must not snapshot mid-scroll.
        mounter.follow_scroll(scroll_id, CGPoint::new(0.0, 80.0), false);
        mounter.apply(MountBatch {
            items: vec![MountItem::Frame {
                id: outside_id,
                frame: bounds(60.0, 20.0),
            }],
        });
        let (dirty, queued, _) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        assert!(
            !dirty && !queued,
            "follow_scroll + unrelated batch must not snapshot mid-scroll"
        );
        assert!(mounter.preview_gesture_nodes.contains_key(&snap_id));
        // Scroll end hands off diffClamp snap to preview_anim_nodes without snapshotting mid-snap;
        // snap completion refreshes once via drivers_epoch.
        mounter.scroll_ended(scroll_id);
        let (dirty, queued, _) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        assert!(
            !dirty && !queued,
            "scroll_ended starting a diffClamp snap must wait for the snap to settle"
        );
        tick_anim(&mut mounter, 2.0);
        tick_anim(&mut mounter, 2.0 + 1.0 / 60.0);
        tick_anim(&mut mounter, 2.10);
        let (dirty, queued, _) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        assert!(
            !dirty && !queued,
            "settling diffClamp snap must not snapshot mid-flight"
        );
        tick_anim(&mut mounter, 2.25);
        let (dirty, queued, g_snap) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        assert!(
            dirty && queued,
            "diffClamp snap completion must refresh via drivers_epoch"
        );
        crate::system_context_menu::test_refresh_now(&container, g_snap);
        // Non-animated programmatic scrollTo emits no ScrollEnd on iOS: discrete scroll refreshes immediately
        // (scroll_value advances 80 -> 120 so diffClamp moves 0 -> 40 after snapping to 0).
        mounter.follow_scroll(scroll_id, CGPoint::new(0.0, 120.0), true);
        let (dirty, queued, g_discrete_scroll) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        assert!(
            dirty && queued,
            "non-animated programmatic scroll from outside preview must refresh immediately"
        );
        crate::system_context_menu::test_refresh_now(&container, g_discrete_scroll);
        assert!(!mounter.preview_anim_nodes.contains_key(&snap_id));
        // Discrete AnimationOp::Set on a view sharing an endless loop refreshes once while loop stays silent.
        mounter.apply(MountBatch {
            items: vec![MountItem::Animation(
                nsh_core::animation::AnimationOp::Set {
                    node: 2,
                    value: 24.0,
                },
            )],
        });
        let (dirty, queued, g_discrete_set) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        assert!(
            dirty && queued,
            "discrete AnimationOp::Set on preview binding must refresh once"
        );
        crate::system_context_menu::test_refresh_now(&container, g_discrete_set);
        assert!(
            mounter
                .preview_anim_nodes
                .get(&both_id)
                .is_some_and(|n| n.len() == 1 && n.contains(&1))
        );
        tick_anim(&mut mounter, 2.45);
        tick_anim(&mut mounter, 2.65);
        let (dirty, queued, _) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        assert!(
            !dirty && !queued,
            "endless loop must stay silent after discrete scroll and Set refreshes"
        );
        // Native component whose only animation binding is one of its own props
        // stays silent while running and refreshes once when it finishes.
        let ring_id: NodeId = 108;
        mounter.apply(MountBatch {
            items: vec![
                MountItem::Create {
                    id: ring_id,
                    kind: ViewKind::Native,
                },
                MountItem::Frame {
                    id: ring_id,
                    frame: bounds(24.0, 24.0),
                },
                MountItem::Insert {
                    parent: preview_id,
                    child: ring_id,
                    before: None,
                },
                MountItem::Component {
                    id: ring_id,
                    name: "test/ring".into(),
                },
                MountItem::ComponentPropSlots {
                    id: ring_id,
                    names: vec!["progress".into()],
                },
                MountItem::Animation(nsh_core::animation::AnimationOp::CreateValue {
                    node: 5,
                    value: 0.0,
                }),
                MountItem::AnimationBindings {
                    id: ring_id,
                    bindings: vec![(nsh_core::animation::AnimationProp::ComponentSlot(0), 5)],
                },
                MountItem::Animation(nsh_core::animation::AnimationOp::Start {
                    node: 5,
                    animation: 30,
                    driver: nsh_core::animation::Driver::Timing {
                        to: 1.0,
                        duration_ms: 200.0,
                        easing: nsh_core::animation::Easing::Linear,
                        delay_ms: 0.0,
                        frame_rate: None,
                    },
                }),
            ],
        });
        let (_, queued_ring_mount, g_ring_mount) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        if queued_ring_mount {
            crate::system_context_menu::test_refresh_now(&container, g_ring_mount);
        }
        tick_anim(&mut mounter, 3.0);
        tick_anim(&mut mounter, 3.0 + 1.0 / 60.0);
        tick_anim(&mut mounter, 3.1);
        let (dirty, queued, _) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        assert!(
            !dirty && !queued,
            "running native component prop animation must not snapshot per frame"
        );
        assert!(ring_progress.get() > 0.0 && ring_progress.get() < 1.0);
        assert!(mounter.preview_anim_nodes.contains_key(&ring_id));
        tick_anim(&mut mounter, 3.25);
        let (dirty, queued, g_ring_done) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        assert!(
            dirty && queued,
            "finishing native component prop animation must refresh the preview"
        );
        assert!((ring_progress.get() - 1.0).abs() < 1e-6);
        crate::system_context_menu::test_refresh_now(&container, g_ring_done);
        assert!(!mounter.preview_anim_nodes.contains_key(&ring_id));

        // 4b. Endless KeyframeAnimation schedules no settle redraw; finite LayoutAnimation
        // and style transitions schedule a trailing settle redraw once their duration expires.
        let pulse_id: NodeId = 109;
        mounter.apply(MountBatch {
            items: vec![
                MountItem::Create {
                    id: pulse_id,
                    kind: ViewKind::View,
                },
                MountItem::Frame {
                    id: pulse_id,
                    frame: bounds(20.0, 20.0),
                },
                MountItem::Insert {
                    parent: preview_id,
                    child: pulse_id,
                    before: None,
                },
                MountItem::ViewStyle {
                    id: pulse_id,
                    style: Box::new(ViewStyle {
                        animation: Some(nsh_core::KeyframeAnimation::new(
                            nsh_core::Keyframes::Pulse,
                        )),
                        ..ViewStyle::default()
                    }),
                },
            ],
        });
        let (_, queued_pulse, g_pulse) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        assert!(queued_pulse);
        assert!(
            !crate::system_context_menu::test_has_pending_settle(&container),
            "endless keyframe animation must not schedule a settle redraw"
        );
        crate::system_context_menu::test_refresh_now(&container, g_pulse);
        let (dirty, queued, _) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        assert!(!dirty && !queued);

        let layout_row_id: NodeId = 110;
        let fade_600 = nsh_core::LayoutTransition::new(nsh_core::LayoutCurve::EaseOut, 600.0);
        mounter.apply(MountBatch {
            items: vec![
                MountItem::LayoutAnimation(nsh_core::LayoutAnimation {
                    create: Some(fade_600),
                    update: None,
                    delete: Some(fade_600),
                }),
                MountItem::Create {
                    id: layout_row_id,
                    kind: ViewKind::View,
                },
                MountItem::Frame {
                    id: layout_row_id,
                    frame: bounds(180.0, 30.0),
                },
                MountItem::Insert {
                    parent: preview_id,
                    child: layout_row_id,
                    before: None,
                },
            ],
        });
        let (dirty, queued, g_layout) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        assert!(dirty && queued);
        assert!(
            crate::system_context_menu::test_has_pending_settle(&container),
            "600 ms layout animation must record a settle deadline"
        );
        // First immediate pass runs mid-fade and keeps a trailing settle redraw queued.
        crate::system_context_menu::test_refresh_now(&container, g_layout);
        let (dirty_after, queued_after, _) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        assert!(
            !dirty_after && queued_after,
            "trailing settle redraw must remain queued after mid-animation snapshot"
        );
        let after_image = current_image().expect("snapshot after animations and snap settled");

        // 5. Dismissal while content changes cancels queued refreshes and ignores new updates.
        mounter.apply(MountBatch {
            items: vec![text_item("Changing right before dismiss")],
        });
        let (_, queued_before_dismiss, g_stale) =
            crate::system_context_menu::test_refresh_state(&container).unwrap();
        assert!(queued_before_dismiss);
        crate::system_context_menu::test_clear_active_preview(&container);
        assert!(!crate::system_context_menu::has_active_preview());
        mounter.apply(MountBatch {
            items: vec![
                text_item("Mutated during dismissal"),
                MountItem::Frame {
                    id: preview_id,
                    frame: bounds(300.0, 260.0),
                },
            ],
        });
        crate::system_context_menu::test_refresh_now(&container, g_stale);
        assert_eq!(controller.preferredContentSize(), CGSize::new(240.0, 160.0));
        assert!(std::ptr::eq(&*after_image, &*current_image().unwrap()));

        // 6. Releasing the preview controller without willEnd self-prunes tracking.
        objc2::rc::autoreleasepool(|_| {
            let transient = crate::system_context_menu::test_build_preview(&container, mtm)
                .expect("rebuilt preview");
            assert!(crate::system_context_menu::has_active_preview());
            drop(transient);
        });
        assert!(!crate::system_context_menu::has_active_preview());

        drop(controller);
        drop(mounter);
        drop(engine);
    }

    /// A view that took the touches keeps the pinch, rotation and pan of the
    /// views around it off, and the pinch of a scroll view that zooms, until
    /// it lets go (#9192).
    #[test]
    fn a_responder_blocks_the_pinches_and_rotations_around_it() {
        use std::cell::RefCell;

        use dispatch2::MainThreadBound;
        use nsh_core::prelude::*;

        struct NoopSink;
        impl nsh_engine::MountSink for NoopSink {
            fn submit(&self, _batch: MountBatch) {}
        }

        #[component]
        fn EmptyApp() -> impl IntoElement {
            view()
        }

        // SAFETY: the views are made, used and dropped on this thread alone,
        // outside any window, as in the tests above.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let engine = nsh_engine::Engine::start(
            nsh_engine::EngineConfig::new(
                nsh_engine::App::Rust(nsh_engine::Root::of::<EmptyApp>()),
            ),
            crate::text::CoreTextEngine::default,
            NoopSink,
        )
        .expect("engine starts");
        // Never dropped, even by a failed assertion: dropping the mounter's
        // cell waits for the main thread, which no test runs.
        let shared = std::mem::ManuallyDrop::new(SharedMounter::new(MainThreadBound::new(
            RefCell::new(None),
            mtm,
        )));
        let mut mounter = Mounter::new(
            mtm,
            UIView::new(mtm),
            &engine,
            SharedMounter::clone(&shared),
            None,
            std::sync::Arc::new(nsh_engine::Access::default()),
            crate::component::Components::default(),
        );

        let (scroll, outer, inner) = (10, 11, 12);
        let make = |parent, child, kind| {
            [
                MountItem::Create { id: child, kind },
                MountItem::Insert {
                    parent,
                    child,
                    before: None,
                },
            ]
        };
        let mut events = EventMask::default();
        for kind in [
            EventKind::PinchStart,
            EventKind::RotationStart,
            EventKind::PanStart,
        ] {
            events.set(kind, true);
        }
        mounter.apply(MountBatch {
            items: make(nsh_core::ROOT_ID, scroll, ViewKind::Scroll)
                .into_iter()
                .chain(make(scroll, outer, ViewKind::View))
                .chain(make(outer, inner, ViewKind::View))
                .chain([outer, inner].map(|id| MountItem::Events { id, events }))
                .collect(),
        });
        let zooms = |pinch| {
            let mut behavior = nsh_core::ScrollBehavior::default();
            behavior.max_zoom = 4.0;
            behavior.pinch = pinch;
            MountBatch {
                items: vec![MountItem::ScrollBehavior {
                    id: scroll,
                    behavior: Box::new(behavior),
                }],
            }
        };
        mounter.apply(zooms(true));

        // Whether each of them is on: the scroll view's pan and pinch, then
        // the pan, pinch and rotation of the outer and the inner view.
        let on = |mounter: &Mounter| -> [Vec<bool>; 3] {
            let view = mounter.slot(scroll).expect("scroll slot").native.view();
            let scroll = view.downcast_ref::<UIScrollView>().expect("a scroll view");
            let own = |id| {
                let g = &mounter.slot(id).expect("slot").gestures;
                g.moving().map(|g| g.isEnabled()).collect::<Vec<_>>()
            };
            let mut around = vec![scroll.panGestureRecognizer().isEnabled()];
            around.extend(scroll.pinchGestureRecognizer().map(|p| p.isEnabled()));
            [around, own(outer), own(inner)]
        };
        let command = |command| MountBatch {
            items: vec![MountItem::Command { id: inner, command }],
        };
        let before = on(&mounter);
        assert_eq!(before, [vec![true; 2], vec![true; 3], vec![true; 3]]);

        mounter.apply(command(Command::SetJsResponder { block: true }));
        let held = on(&mounter);
        assert!(held[0].iter().chain(&held[1]).all(|on| !on), "{held:?}");
        assert_eq!(held[2], vec![true; 3], "its own gestures go on");

        // A change of the scroll view meanwhile does not bring its pinch back.
        mounter.apply(zooms(true));
        assert!(!on(&mounter)[0][1]);

        mounter.apply(command(Command::ClearJsResponder));
        assert_eq!(on(&mounter), before);

        // One the app turned off meanwhile stays off.
        mounter.apply(command(Command::SetJsResponder { block: true }));
        mounter.apply(zooms(false));
        mounter.apply(command(Command::ClearJsResponder));
        assert_eq!(on(&mounter)[0], [true, false]);
    }

    #[test]
    fn a_pixel_buffer_shows_until_the_next_one_is_ready() {
        use dispatch2::MainThreadBound;
        use nsh_core::{ImageOptions, MountBatch, prelude::*};

        struct NoopSink;
        impl nsh_engine::MountSink for NoopSink {
            fn submit(&self, _batch: MountBatch) {}
        }

        #[component]
        fn EmptyApp() -> impl IntoElement {
            view()
        }

        // SAFETY: the views are made, used and dropped on this test thread
        // alone, never attached to a UIWindow.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let engine = nsh_engine::Engine::start(
            nsh_engine::EngineConfig::new(
                nsh_engine::App::Rust(nsh_engine::Root::of::<EmptyApp>()),
            ),
            crate::text::CoreTextEngine::default,
            NoopSink,
        )
        .expect("engine starts");
        let shared = SharedMounter::new(MainThreadBound::new(RefCell::new(None), mtm));
        let mut mounter = Mounter::new(
            mtm,
            UIView::new(mtm),
            &engine,
            shared.clone(),
            None,
            std::sync::Arc::new(nsh_engine::Access::default()),
            crate::component::Components::default(),
        );
        let id = 10;
        mounter.apply(MountBatch {
            items: vec![
                MountItem::Create {
                    id,
                    kind: ViewKind::Image,
                },
                MountItem::Insert {
                    parent: nsh_core::ROOT_ID,
                    child: id,
                    before: None,
                },
                MountItem::Frame {
                    id,
                    frame: Bounds::new(point(px(0.0), px(0.0)), size(px(16.0), px(16.0))),
                },
            ],
        });

        // Loads run, but what they call on the main queue never does here:
        // the test ends them itself.
        let buffers =
            std::array::from_fn::<_, 6, _>(|i| crate::image::tests::pixel_buffer(i as u8));
        // Sets a source; the load it started.
        let show = |m: &mut Mounter, source: Option<&ImageSource>, options: &ImageOptions| {
            m.apply(MountBatch {
                items: vec![MountItem::Image {
                    id,
                    source: source.cloned(),
                    resize_mode: ResizeMode::Stretch,
                    options: options.clone(),
                }],
            });
            let key = m.slot(id).unwrap().image_key.clone()?;
            let request = m.images.inflight_id(&key)?;
            Some((request, key))
        };
        let plain = ImageOptions::default();
        let end = |m: &mut Mounter, load: &Option<(u64, String)>, i: usize| {
            let (request, key) = load.as_ref().unwrap();
            m.image_loaded(*request, key, Ok(buffers[i].1.clone()));
        };
        // SAFETY: plain getters.
        let shown = |m: &Mounter| unsafe { m.slot(id).unwrap().decor.picture_layer().contents() };
        let shows = |m: &Mounter, i: usize| {
            // SAFETY: a plain getter.
            let image = unsafe { buffers[i].1.image.CGImage() }.unwrap();
            shown(m).is_some_and(|c| std::ptr::eq((&raw const *c).cast(), &raw const *image))
        };
        let source = |i: usize| Some(&buffers[i].0);
        let m = &mut mounter;

        let first = show(m, source(0), &plain);
        assert!(shown(m).is_none());
        end(m, &first, 0);
        assert!(shows(m, 0));

        // The last buffer stays while the next one loads, which then takes
        // its place at once.
        let fades = ImageOptions {
            fade_ms: Some(10_000.0),
            ..Default::default()
        };
        let next = show(m, source(1), &fades);
        assert!(shows(m, 0));
        end(m, &next, 1);
        assert!(shows(m, 1));
        let fade = objc2_foundation::ns_string!("fade");
        let layer = m.slot(id).unwrap().decor.picture_layer();
        // SAFETY: querying the layer's animations.
        assert!(unsafe { layer.animationForKey(fade) }.is_none());

        // Buffers that come faster than they load: the first of them still
        // gets to show, whatever came after it, and the others do not.
        let first = show(m, source(2), &plain);
        let second = show(m, source(3), &plain);
        let last = show(m, source(4), &plain);
        assert!(shows(m, 1));
        end(m, &second, 3);
        assert!(shows(m, 1));
        end(m, &first, 2);
        assert!(shows(m, 2));
        end(m, &last, 4);
        assert!(shows(m, 4));

        // Back to a buffer that still loads: it is the source's again, and
        // still gets to show if another one comes.
        let first = show(m, source(2), &plain);
        show(m, source(3), &plain);
        assert_eq!(show(m, source(2), &plain), first);
        end(m, &first, 2);
        assert!(shows(m, 2));
        let s = m.slot(id).unwrap();
        assert!(s.image_shown && s.image_key.is_none() && s.image_earlier.is_none());
        let first = show(m, source(3), &plain);
        show(m, source(5), &plain);
        show(m, source(3), &plain);
        let last = show(m, source(4), &plain);
        end(m, &first, 3);
        assert!(shows(m, 3) && !m.slot(id).unwrap().image_shown);
        end(m, &last, 4);
        assert!(shows(m, 4));

        // One that is its own placeholder shows as the source's, and does not
        // stay the first of those that follow.
        let itself = ImageOptions {
            placeholder: Some(buffers[0].0.clone()),
            ..Default::default()
        };
        show(m, None, &plain);
        let own = show(m, source(0), &itself);
        end(m, &own, 0);
        let s = m.slot(id).unwrap();
        assert!(s.image_shown && s.image_key.is_none() && s.placeholder_key.is_none());
        assert!(shows(m, 0));

        // Nor does one whose load other filters cancel.
        let first = show(m, source(1), &plain);
        show(m, source(2), &plain);
        assert_eq!(show(m, source(1), &plain), first);
        assert!(m.slot(id).unwrap().image_earlier.is_some());
        let mut style = m.slot(id).unwrap().style.clone();
        style.effects = Some(std::sync::Arc::new(nsh_core::Effects {
            filters: vec![nsh_core::Filter::Blur(px(2.0))],
            ..Default::default()
        }));
        m.apply(MountBatch {
            items: vec![MountItem::ViewStyle {
                id,
                style: Box::new(style),
            }],
        });
        assert!(m.slot(id).unwrap().image_earlier.is_none());
        let last = show(m, source(4), &plain);
        end(m, &last, 4);
        assert!(shows(m, 4));

        // One that fails leaves nothing behind; its placeholder loads only
        // then.
        let held = ImageOptions {
            placeholder: Some(buffers[0].0.clone()),
            ..Default::default()
        };
        let waits = |m: &Mounter| m.slot(id).unwrap().placeholder_key.is_some();
        let failed = show(m, source(5), &held);
        assert!(shows(m, 4) && !waits(m));
        let (request, key) = failed.unwrap();
        m.image_loaded(request, &key, Err("failed".into()));
        assert!(shown(m).is_none() && waits(m));

        // Any other change of source clears the view, as it always did.
        let other = ImageSource {
            uri: "test://missing.png".into(),
            ..Default::default()
        };
        for next in [Some(&other), None] {
            let buffer = show(m, source(0), &plain);
            assert!(shown(m).is_none());
            end(m, &buffer, 0);
            assert!(shows(m, 0));
            // The load of a buffer that never showed goes with it.
            show(m, source(1), &plain);
            show(m, source(2), &plain);
            assert!(m.slot(id).unwrap().image_earlier.is_some());
            show(m, next, &plain);
            assert!(shown(m).is_none());
            assert!(m.slot(id).unwrap().image_earlier.is_none());
        }
    }
}
