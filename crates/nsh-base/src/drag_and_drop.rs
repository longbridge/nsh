//! `Draggable` and `DropTarget`: dragging one view onto another inside the
//! app (a row into a group, a header to a new place), as GPUI's `on_drag`,
//! `can_drop`, `drag_over` and `on_drop` do. Drops from outside the app
//! (files, links) stay `onFileDrop`'s.
//!
//! # A drag
//!
//! It runs in Rust, on the core's touch responder, as a `DockArea`'s tab
//! does (`dock/tab_group.rs`): a pointer (a mouse, a trackpad, a pen; any
//! press on the desktops) drags once it moves [`DRAG_SLOP`], a finger
//! after a long press, so a click is still a press and a swipe still
//! scrolls. When it starts, every `DropTarget` of the surface that is not
//! disabled is measured in the root view's coordinates and asked whether
//! it takes the value (`canDrop`: a Rust closure at once, the app's JS
//! function in the next JS turn; until it answers, the target takes
//! nothing). Each move picks the smallest measured target under the
//! pointer that takes the value: it hears `onDragEnter`, `onDragOver` with
//! the pointer in its own coordinates (to put an insertion line before or
//! after), and `onDragLeave`, and its `data-drag-over` flag is set. The
//! release over it drops (`onDrop`); anywhere else, Escape, or a gesture
//! the system takes away cancels. The source hears `onDragStart` and
//! `onDragEnd` (`dropped`), and its `data-dragging` flag is set meanwhile.
//!
//! # Scrolling
//!
//! While it drags, about once a frame, the innermost scroll view under
//! the pointer (in the source's window or modal) scrolls toward the edge
//! the pointer is near ([`ElementRef::auto_scroll`], as an editor's
//! selection does past its edge), whichever list the source is in. When that moves the view, the targets are measured again and
//! the pointer is over what is under it now.
//!
//! # The preview
//!
//! With `renderPreview`, the app's view follows the pointer in an overlay
//! over everything, taking no touches, its top left corner at the pointer.
//! Without it the source itself follows the pointer (by a transform, above
//! its siblings) and springs back when nothing takes it. Both move in the
//! frame the pointer does.
//!
//! The value is the app's: any JSON value from JS, any `'static` value from
//! Rust ([`DragValue`]).

use std::{any::Any, cell::RefCell, fmt, rc::Rc};

use nsh_core::{
    JsonValue,
    element::{Callback, JsHost, JsIn, JsKind, JsOwned, JsValue, PropError, Renderer, TsTypes},
    geometry::{Bounds, Point, Points},
    prelude::*,
};

/// How far the pointer moves on a `Draggable` before it drags it.
pub const DRAG_SLOP: Points = px(4.0);

/// What a drag carries from a [`Draggable`] to the [`DropTarget`]s: any
/// value. One a JS app passes is its JSON value ([`DragValue::json`]); Rust
/// reads its own back with [`DragValue::downcast_ref`]. Clones share it.
#[derive(Clone)]
pub struct DragValue(Rc<dyn Any>);

impl DragValue {
    /// A drag of `value`.
    pub fn new<T: Any>(value: T) -> Self {
        Self(Rc::new(value))
    }

    /// The value, when it is a `T`.
    pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
        self.0.downcast_ref()
    }

    /// The value a JS app dragged, as JSON.
    pub fn json(&self) -> Option<&JsonValue> {
        self.downcast_ref()
    }
}

/// JSON's `null`.
impl Default for DragValue {
    fn default() -> Self {
        Self::new(JsonValue::Null)
    }
}

impl PartialEq for DragValue {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Debug for DragValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.json() {
            Some(json) => write!(f, "DragValue({json})"),
            None => f.write_str("DragValue(..)"),
        }
    }
}

/// A JS value is kept as its JSON value (`JSON.stringify`'s view of it);
/// JS gets it back as a new value equal to it, and `undefined` for a value
/// Rust made.
impl JsValue for DragValue {
    fn ts_type(_types: &mut TsTypes) -> String {
        "unknown".into()
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        JsonValue::from_js(value).map(Self::new)
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        match self.json() {
            Some(json) => json.to_js(host),
            None => Ok(JsOwned::new(host, host.undefined())),
        }
    }
}

/// Whether a [`DropTarget`] takes a drag's value (GPUI's `can_drop`).
#[derive(Clone)]
pub enum CanDrop {
    /// A Rust function.
    Custom(Rc<dyn Fn(&DragValue) -> bool>),
    /// The app's JS function, asked once per drag in the next JS turn.
    Js(Callback<DragValue, bool>),
}

impl CanDrop {
    /// The values `f` says.
    pub fn new(f: impl Fn(&DragValue) -> bool + 'static) -> Self {
        Self::Custom(Rc::new(f))
    }
}

impl<F: Fn(&DragValue) -> bool + 'static> From<F> for CanDrop {
    fn from(f: F) -> Self {
        Self::new(f)
    }
}

impl PartialEq for CanDrop {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Custom(a), Self::Custom(b)) => Rc::ptr_eq(a, b),
            // Two JS functions differ, as a calendar's matchers do: it is
            // read only when a drag starts.
            _ => false,
        }
    }
}

impl fmt::Debug for CanDrop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Custom(_) => f.write_str("Custom"),
            Self::Js(_) => f.write_str("Js"),
        }
    }
}

impl JsValue for CanDrop {
    fn ts_type(_types: &mut TsTypes) -> String {
        "((value: unknown) => boolean)".into()
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        match value.kind() {
            JsKind::Function => {
                <Callback<DragValue, bool> as nsh_core::element::Arg>::from_js(value).map(Self::Js)
            }
            _ => Err(value.expected("a function")),
        }
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        Ok(JsOwned::new(host, host.undefined()))
    }
}

/// The props of [`Draggable`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct DraggableProps {
    /// What the drag carries to the targets (the dragged item's id): any
    /// JSON value.
    pub value: Prop<DragValue>,
    /// No drag starts; presses still reach the children.
    #[prop(default)]
    pub disabled: Prop<bool>,
    /// What follows the pointer while it drags, given the value, in an
    /// overlay over everything. Without it the view itself follows the
    /// pointer.
    pub render_preview: Prop<Option<Renderer<DragValue>>>,
    /// The content: the app's view, whose `data-dragging:` classes (and
    /// `group-data-dragging:` inside, under `group`) apply while it drags.
    pub children: Prop<Children>,
}

/// The events of a [`Draggable`].
#[derive(Debug, Clone, PartialEq, Event)]
pub enum DraggableEvent {
    /// A drag of it started, past the slop.
    #[args(value)]
    DragStart(DragValue),
    /// The drag ended: dropped on a target that took it, or not (released
    /// elsewhere, Escape, the gesture taken away).
    #[args(value, dropped)]
    DragEnd(DragValue, bool),
}

/// The props of [`DropTarget`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct DropTargetProps {
    /// Whether it takes a value (GPUI's `can_drop`): asked once per drag,
    /// when it starts (a JS function in the next JS turn). Without it, it
    /// takes every value.
    pub can_drop: Prop<Option<CanDrop>>,
    /// It takes nothing.
    #[prop(default)]
    pub disabled: Prop<bool>,
    /// The content, whose `data-drag-over:` classes (and
    /// `group-data-drag-over:` inside, under `group`) apply while a drag it
    /// takes is over it.
    pub children: Prop<Children>,
}

/// The events of a [`DropTarget`]. Positions are the pointer's in the
/// target, which is `width` by `height`.
#[derive(Debug, Clone, PartialEq, Event)]
pub enum DropTargetEvent {
    /// A drag it takes came over it.
    #[args(value)]
    DragEnter(DragValue),
    /// A drag it takes moved over it (and when it came).
    #[args(value, x, y, width, height)]
    DragOver(DragValue, Points, Points, Points, Points),
    /// The drag left it without dropping: moved away, or ended elsewhere.
    #[args(value)]
    DragLeave(DragValue),
    /// The drag was released over it.
    #[args(value, x, y, width, height)]
    Drop(DragValue, Points, Points, Points, Points),
}

/// A registered [`DropTarget`].
struct Target {
    id: u64,
    view: ElementRef,
    can_drop: Prop<Option<CanDrop>>,
    disabled: Prop<bool>,
    emit: Rc<dyn Fn(DropTargetEvent)>,
}

/// The surface's drop targets, and the ids of the views of this module.
#[derive(Default)]
struct Targets {
    all: Vec<Rc<Target>>,
    next: u64,
}

/// [`Targets`] as the surface keeps them: a registry nothing tracks.
#[derive(Clone, Default)]
struct Registry(Rc<RefCell<Targets>>);

impl Registry {
    fn get() -> Rc<RefCell<Targets>> {
        global::<Registry>().get_untracked().0
    }

    /// A new id.
    fn next_id() -> u64 {
        let targets = Self::get();
        let mut t = targets.borrow_mut();
        t.next += 1;
        t.next
    }
}

/// The surface's drag in progress.
#[derive(Clone, Default)]
struct Session(Option<Drag>);

#[derive(Clone)]
struct Drag {
    /// The [`Draggable`] it started on.
    source: u64,
    value: DragValue,
    /// Where the pointer was when it started, and is, in the root view.
    start: Point<Points>,
    pointer: Point<Points>,
    /// The target under the pointer that takes it.
    over: Option<u64>,
    /// What it measured and asked of the targets.
    zones: Rc<RefCell<Zones>>,
}

#[derive(Default)]
struct Zones {
    /// Each target's frame and whether it takes the value (`None`: not
    /// answered yet).
    targets: Vec<(Rc<Target>, Bounds<Points>, Option<bool>)>,
    /// Where the source was when the drag started, and how far scrolling
    /// has carried it since (the view itself following the pointer takes
    /// it back).
    source: Option<Point<Points>>,
    shift: Point<Points>,
}

impl Drag {
    /// The smallest target under `at` that takes the value.
    fn target_at(&self, at: Point<Points>) -> Option<(Rc<Target>, Bounds<Points>)> {
        let zones = self.zones.borrow();
        zones
            .targets
            .iter()
            .filter(|(_, b, takes)| *takes == Some(true) && b.contains(&at))
            .min_by(|(_, a, _), (_, b, _)| {
                let area = |b: &Bounds<Points>| b.size.width.0 * b.size.height.0;
                area(a).total_cmp(&area(b))
            })
            .map(|(t, b, _)| (t.clone(), *b))
    }

    fn target(&self, id: u64) -> Option<(Rc<Target>, Bounds<Points>)> {
        let zones = self.zones.borrow();
        zones
            .targets
            .iter()
            .find(|(t, _, _)| t.id == id)
            .map(|(t, b, _)| (t.clone(), *b))
    }
}

/// `at` in `bounds`, with its size: a [`DropTargetEvent`]'s position.
fn within(at: Point<Points>, bounds: Bounds<Points>) -> (Points, Points, Points, Points) {
    (
        at.x - bounds.origin.x,
        at.y - bounds.origin.y,
        bounds.size.width,
        bounds.size.height,
    )
}

/// A view the user drags onto a [`DropTarget`] of the app, carrying
/// `value`. It owns the gesture and leaves its look to the app: its
/// `class` and `style` style it, `data-dragging:` classes while it drags.
/// A press and a context menu reach it as before: a drag starts only once
/// a pointer moved [`DRAG_SLOP`] (a finger after a long press). The
/// preview is the app's `renderPreview` at the pointer, else the view
/// itself, moved with the pointer. Escape cancels the drag. See the
/// module's documentation.
#[component]
pub fn Draggable(props: DraggableProps, cx: Scope<DraggableEvent>) -> impl IntoElement {
    let session = global::<Session>();
    let id = Registry::next_id();
    let mine = computed(move || {
        session.with(|s| {
            s.0.as_ref()
                .filter(|d| d.source == id)
                .map(|d| d.value.clone())
        })
    });
    // A terminal's pointer is a mouse: it has no fingers.
    let desktop = is_desktop() || crate::terminal::is_terminal();
    let hovered = stored(false);
    let armed = stored(false);
    let disabled = props.disabled;
    let render = props.render_preview;
    // Without a preview of the app's the view itself moves, by a transform
    // made only then; the preview's place exists while it drags. Both
    // follow the pointer in the frame it moves.
    let own = render
        .with_untracked(Option::is_none)
        .then(|| (animated_value(0.0), animated_value(0.0)));
    let preview_at = stored(None::<(AnimatedValue, AnimatedValue)>);
    let me = element_ref();
    let ticker = stored(None::<Spawned<()>>);
    let follow = move |drag: &Drag| {
        if let Some((x, y)) = preview_at.get() {
            x.set(drag.pointer.x.0);
            y.set(drag.pointer.y.0);
        }
        if let Some((dx, dy)) = own {
            let shift = drag.zones.borrow().shift;
            dx.set((drag.pointer.x - drag.start.x - shift.x).0);
            dy.set((drag.pointer.y - drag.start.y - shift.y).0);
        }
    };
    let end = move |dropped: bool| {
        let Some(drag) = session.with_untracked(|s| s.0.clone()) else {
            return;
        };
        if drag.source != id {
            return;
        }
        session.set(Session(None));
        if let Some(t) = ticker.replace(None) {
            t.cancel();
        }
        if !dropped && let Some((target, _)) = drag.over.and_then(|o| drag.target(o)) {
            (target.emit)(DropTargetEvent::DragLeave(drag.value.clone()));
        }
        if let Some((dx, dy)) = own {
            if dropped {
                dx.set(0.0);
                dy.set(0.0);
            } else {
                let spring = Spring::new(250.0);
                dx.spring(0.0, spring);
                dy.spring(0.0, spring);
            }
        }
        cx.emit(DraggableEvent::DragEnd(drag.value, dropped));
    };
    let move_to = move |at: Point<Points>| {
        let Some(mut drag) = session.with_untracked(|s| s.0.clone()) else {
            return;
        };
        if drag.source != id {
            return;
        }
        drag.pointer = at;
        follow(&drag);
        let now = drag.target_at(at);
        let now_id = now.as_ref().map(|(t, _)| t.id);
        if now_id != drag.over {
            if let Some((old, _)) = drag.over.and_then(|o| drag.target(o)) {
                (old.emit)(DropTargetEvent::DragLeave(drag.value.clone()));
            }
            if let Some((new, _)) = &now {
                (new.emit)(DropTargetEvent::DragEnter(drag.value.clone()));
            }
        }
        if let Some((target, bounds)) = &now {
            let (x, y, w, h) = within(at, *bounds);
            (target.emit)(DropTargetEvent::DragOver(drag.value.clone(), x, y, w, h));
        }
        drag.over = now_id;
        session.set(Session(Some(drag)));
    };
    let start = move |at: Point<Points>| {
        let value = props.value.get_untracked();
        let zones = Rc::new(RefCell::new(Zones::default()));
        session.set(Session(Some(Drag {
            source: id,
            value: value.clone(),
            start: at,
            pointer: at,
            over: None,
            zones: zones.clone(),
        })));
        cx.emit(DraggableEvent::DragStart(value.clone()));
        let targets: Vec<Rc<Target>> = Registry::get()
            .borrow()
            .all
            .iter()
            .filter(|t| !t.disabled.get_untracked())
            .cloned()
            .collect();
        spawn(async move {
            let pending: Vec<_> = targets
                .iter()
                .map(|t| {
                    let asked = match t.can_drop.get_untracked() {
                        None => Ok(true),
                        Some(CanDrop::Custom(f)) => Ok(f(&value)),
                        Some(CanDrop::Js(f)) => Err(f.call_async(value.clone())),
                    };
                    (t.clone(), t.view.measure(), asked)
                })
                .collect();
            for (target, frame, asked) in pending {
                let Some(m) = frame.await else { continue };
                let bounds = Bounds {
                    origin: m.page,
                    size: m.frame.size,
                };
                let takes = match asked {
                    Ok(takes) => takes,
                    Err(answer) => answer.await.unwrap_or(false),
                };
                zones
                    .borrow_mut()
                    .targets
                    .push((target, bounds, Some(takes)));
            }
            zones.borrow_mut().source = me.measure().await.map(|m| m.page);
            // The pointer may be over a target already.
            let pointer = session.with_untracked(|s| {
                s.0.as_ref()
                    .filter(|d| Rc::ptr_eq(&d.zones, &zones))
                    .map(|d| d.pointer)
            });
            if let Some(pointer) = pointer {
                move_to(pointer);
            }
        });
        let tick = move || {
            let Some(drag) = session.with_untracked(|s| s.0.clone()) else {
                return;
            };
            if drag.source != id {
                return;
            }
            me.auto_scroll(drag.pointer);
            // Measured with the scroll's commit: whatever moved, the
            // targets are measured again and the pointer is over what is
            // under it now.
            spawn(async move {
                let Some(source) = me.measure().await.map(|m| m.page) else {
                    return;
                };
                let moved = {
                    let mut z = drag.zones.borrow_mut();
                    let Some(start) = z.source else { return };
                    let shift = Point::new(source.x - start.x, source.y - start.y);
                    let moved = shift != z.shift;
                    z.shift = shift;
                    moved
                };
                let targets: Vec<_> = drag
                    .zones
                    .borrow()
                    .targets
                    .iter()
                    .map(|(t, ..)| t.clone())
                    .collect();
                let mut changed = moved;
                for target in targets {
                    let Some(m) = target.view.measure().await else {
                        continue;
                    };
                    let mut z = drag.zones.borrow_mut();
                    if let Some(entry) = z.targets.iter_mut().find(|(t, ..)| t.id == target.id)
                        && entry.1.origin != m.page
                    {
                        entry.1.origin = m.page;
                        changed = true;
                    }
                }
                let pointer = session.with_untracked(|s| {
                    s.0.as_ref()
                        .filter(|d| Rc::ptr_eq(&d.zones, &drag.zones))
                        .map(|d| d.pointer)
                });
                if changed && let Some(pointer) = pointer {
                    move_to(pointer);
                }
            });
        };
        let period = std::time::Duration::from_millis(16);
        if let Some(old) = ticker.replace(Some(set_interval(period, tick))) {
            old.cancel();
        }
    };
    // A view taken away mid-drag ends its drag.
    cleanup(move || {
        if session.with_untracked(|s| s.0.as_ref().is_some_and(|d| d.source == id)) {
            session.set(Session(None));
        }
    });
    let dragging = move || mine.with(Option::is_some);
    view()
        .element_ref(&me)
        .project_data("dragging", dragging)
        .when_some(own, |v, (dx, dy)| {
            v.z_index(move || i32::from(dragging()))
                .bind_translate_x(&dx)
                .bind_translate_y(&dy)
        })
        // Off the desktops, a hovering pointer arms the drag at once and a
        // finger after a long press.
        .when(!desktop, |v| {
            v.on_mouse_enter(move |_: &MouseEvent| {
                hovered.replace(true);
            })
            .on_mouse_leave(move |_: &MouseEvent| {
                hovered.replace(false);
            })
            .on_press_down(move || {
                armed.replace(false);
            })
            .on_long_press(move || {
                armed.replace(true);
            })
        })
        .claim_touches(TouchClaim::on_move().ask(move |request: &ClaimRequest| {
            if !(desktop || hovered.get() || armed.get()) || disabled.get_untracked() {
                return;
            }
            let moved = request.event.gesture.delta;
            if moved.x.0.hypot(moved.y.0) >= DRAG_SLOP.0 {
                request.claim();
            }
        }))
        .keep_touches(true)
        .on_responder_grant(move |e: &ResponderEvent| start(e.page))
        .on_responder_move(move |e: &ResponderEvent| move_to(e.page))
        .on_responder_release(move |e: &ResponderEvent| {
            let Some(drag) = session.with_untracked(|s| s.0.clone()) else {
                return;
            };
            if drag.source != id {
                return;
            }
            // A release where the last move was says nothing new.
            if e.page != drag.pointer {
                move_to(e.page);
            }
            let Some(drag) = session.with_untracked(|s| s.0.clone()) else {
                return;
            };
            match drag.over.and_then(|o| drag.target(o)) {
                Some((target, bounds)) => {
                    let (x, y, w, h) = within(e.page, bounds);
                    end(true);
                    (target.emit)(DropTargetEvent::Drop(drag.value, x, y, w, h));
                }
                None => end(false),
            }
        })
        .on_responder_terminate(move |_: &ResponderEvent| end(false))
        .child(props.children)
        // While it drags: Escape cancels, and the app's preview follows
        // the pointer.
        .child(dynamic(move || {
            let value = mine.get()?;
            on_key("escape", move |_| end(false));
            let render = render.get_untracked()?;
            let at = session.with_untracked(|s| s.0.as_ref().map(|d| d.pointer))?;
            let (x, y) = (animated_value(at.x.0), animated_value(at.y.0));
            preview_at.replace(Some((x, y)));
            cleanup(move || {
                preview_at.replace(None);
            });
            Some(
                overlay()
                    .pointer_events(PointerEvents::None)
                    .focusable(false)
                    .left(Points::ZERO)
                    .top(Points::ZERO)
                    .bind_translate_x(&x)
                    .bind_translate_y(&y)
                    .child(render.render("preview", value)),
            )
        }))
}

/// A view a [`Draggable`]'s drag can be dropped on, when `canDrop` takes
/// its value. It leaves its look to the app: `data-drag-over:` classes
/// while a drag it takes is over it, and the events say where the pointer
/// is in it (to put an insertion line before or after). See the module's
/// documentation.
#[component]
pub fn DropTarget(props: DropTargetProps, cx: Scope<DropTargetEvent>) -> impl IntoElement {
    let me = element_ref();
    let id = Registry::next_id();
    let target = Rc::new(Target {
        id,
        view: me,
        can_drop: props.can_drop,
        disabled: props.disabled,
        emit: Rc::new(move |e| cx.emit(e)),
    });
    let targets = Registry::get();
    targets.borrow_mut().all.push(target);
    cleanup(move || targets.borrow_mut().all.retain(|t| t.id != id));
    let session = global::<Session>();
    let over = computed(move || session.with(|s| s.0.as_ref().is_some_and(|d| d.over == Some(id))));
    view()
        .element_ref(&me)
        .project_data("drag-over", move || over.get())
        .child(props.children)
}
