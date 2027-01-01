//! `NshView`: the retained view of one node.
//!
//! The core lays everything out, so a view never measures itself: it sits
//! at the frame the core gave it ([`ViewState::frame`], points in its
//! parent), moved by its parent's scroll offset, a sticky shift and its own
//! transform ([`ViewState::transform`], around its transform origin).
//!
//! Views form a tree of reference-counted nodes: a parent holds its
//! children in drawing order (bottom to top), a child its parent weakly.
//! A view draws itself in [`crate::render`]: shadows and background
//! ([`crate::decor`]), its content (shader, text, image, canvas), its children
//! (clipped to the rounded bounds when `overflow: hidden`), the items it
//! hosts ([`ViewState::natives`]: text editors, headers, ...), then its
//! border, as UIKit draws layer borders over the content.
//!
//! Changing what a view draws calls [`NshView::changed`], which walks up to
//! the root and asks its surface to draw again: all views of a window are
//! drawn in one pass, so damage is the window.

use std::{
    cell::{Cell, Ref, RefCell, RefMut},
    ops::ControlFlow,
    rc::{Rc, Weak},
};

// The scroll position, extent and motion of a `ViewKind::Scroll` view.
pub(crate) use nsh_core::scroll::ScrollState;
use nsh_core::{
    Bounds, EventMask, NodeId, Points, TransformKind, ViewKind, ViewProps, ViewStyle,
    animation::AnimValues,
    geometry::{Size, point},
};

use crate::{geom::Mat4, render::DrawCx};

/// A pointer event a hosted item gets, in its own coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ItemPointer {
    /// What happened.
    pub(crate) kind: crate::input::PointerKind,
    /// Where (points, item coordinates).
    pub(crate) x: f32,
    /// Where.
    pub(crate) y: f32,
    /// Consecutive clicks (1, 2 for a double click, ...).
    pub(crate) clicks: u32,
    /// Shift, Ctrl and Alt.
    pub(crate) modifiers: crate::input::Modifiers,
}

/// Something a view hosts and draws above its children: a text editor, a
/// header with its title and buttons, a dialog. Items take the pointer
/// before the views below them ([`crate::input`]).
pub(crate) trait Hosted {
    /// Draws the item in `size` (points; the context is in item
    /// coordinates).
    fn draw(&self, cx: &mut DrawCx<'_>, size: (f32, f32));

    /// True when the item takes the pointer at `(x, y)` (item coordinates).
    fn hit(&self, x: f32, y: f32, size: (f32, f32)) -> bool {
        x >= 0.0 && y >= 0.0 && x < size.0 && y < size.1
    }

    /// A pointer event while the item has the pointer (it was pressed on
    /// it, or it is under the pointer). True when handled.
    fn pointer(&self, event: &ItemPointer) -> bool {
        let _ = event;
        false
    }

    /// The cursor over `(x, y)`.
    fn cursor(&self, x: f32, y: f32) -> Option<crate::input::Cursor> {
        let _ = (x, y);
        None
    }

    /// Where the last frame drew it, in window coordinates, or `None` when
    /// it was not drawn (hidden, clipped away): items backed by a native
    /// surface (a web view) move it there.
    fn placed(&self, rect: Option<gpui::Bounds<gpui::Pixels>>) {
        let _ = rect;
    }
}

/// An item a view hosts at `rect` (view coordinates).
#[derive(Clone)]
pub(crate) struct Native {
    /// The item.
    pub(crate) item: Rc<dyn Hosted>,
    /// Where it goes.
    pub(crate) rect: nsh_core::Bounds<Points>,
}

/// Everything the mounter set on one view.
pub(crate) struct ViewState {
    /// Node id.
    pub(crate) id: NodeId,
    /// What it is.
    pub(crate) kind: ViewKind,
    /// Frame in the parent (points).
    pub(crate) frame: nsh_core::Bounds<Points>,
    /// Visual style.
    pub(crate) style: Box<ViewStyle>,
    /// Native animation values.
    pub(crate) anim: AnimValues,
    /// Events JS listens to.
    pub(crate) events: EventMask,
    /// Touch, accessibility and test properties.
    pub(crate) props: Box<ViewProps>,
    /// States to report (`TrackStates`), and the current ones.
    pub(crate) tracked: u16,
    /// Current interaction states (pressed, hovered, focused).
    pub(crate) states: u16,
    /// What of the mouse it is counted for ([`crate::input::Watching`]).
    pub(crate) watched: std::cell::Cell<u8>,
    /// Extra translation (sticky list cells, screen transitions).
    pub(crate) shift: (f32, f32),
    /// Extra opacity (press feedback, screen and modal transitions).
    pub(crate) fade: f32,
    /// Not drawn and not hit (screens below the top one of a stack).
    pub(crate) concealed: bool,
    /// Scroll state (scroll views).
    pub(crate) scroll: Option<ScrollState>,
    /// Text content (text views).
    pub(crate) text: Option<crate::text::DrawnText>,
    /// Image content (image views).
    pub(crate) image: Option<crate::image::ImageState>,
    /// Canvas content.
    pub(crate) canvas: Option<crate::canvas::CanvasState>,
    /// What a shader draws under the children ([`crate::shader`]).
    pub(crate) shader: Option<crate::shader::ShaderState>,
    /// Text field (input views).
    pub(crate) input: Option<Rc<crate::text_input::InputState>>,
    /// Hosted items, drawn above the children.
    pub(crate) natives: Vec<Native>,
    /// The area descendants cover outside the bounds (`MountItem::Overflow`):
    /// hit testing looks there too.
    pub(crate) overflow: Option<nsh_core::Bounds<Points>>,
    /// Running layout / style transitions and keyframes.
    pub(crate) live: Option<Box<crate::transition::Live>>,
    /// The number of what it leaves the tree with, or of when it was found
    /// not to leave ([`crate::transition::Removals`]).
    pub(crate) leaves_with: std::cell::Cell<u32>,
}

impl ViewState {
    fn new(id: NodeId, kind: ViewKind) -> Self {
        ViewState {
            id,
            kind,
            frame: Bounds::default(),
            style: Box::default(),
            anim: AnimValues::default(),
            events: EventMask::default(),
            props: Box::default(),
            tracked: 0,
            states: 0,
            watched: Default::default(),
            shift: (0.0, 0.0),
            fade: 1.0,
            concealed: false,
            scroll: matches!(kind, ViewKind::Scroll).then(|| {
                let mut s = ScrollState::default();
                s.can_zoom = true;
                s
            }),
            text: None,
            image: None,
            canvas: None,
            shader: None,
            input: None,
            natives: Vec::new(),
            overflow: None,
            live: None,
            leaves_with: Default::default(),
        }
    }

    /// The opacity it is drawn with.
    pub(crate) fn opacity(&self) -> f32 {
        let live = self.live.as_ref().map_or(1.0, |l| l.opacity());
        self.anim.opacity.unwrap_or(self.style.opacity) * self.fade * live
    }

    /// Its borders, with an animated color.
    pub(crate) fn borders(&self) -> nsh_core::Borders {
        let mut b = self.style.borders;
        if let Some(c) = self.anim.border_color {
            b.colors = [c; 4];
        }
        b
    }

    /// Its background color, animated or not.
    pub(crate) fn background(&self) -> nsh_core::Color {
        self.anim.background.unwrap_or(self.style.background_color)
    }

    /// The corner radii (top left, top right, bottom right, bottom left),
    /// clamped as CSS clamps them to the box.
    pub(crate) fn radii(&self) -> [f32; 4] {
        let s = &self.style;
        let mut r: [f32; 4] = s
            .corner_radius
            .to_array()
            .map(|r| r.unwrap_or(s.border_radius).0);
        let (w, h) = (self.frame.size.width.0, self.frame.size.height.0);
        let sums = [r[0] + r[1], r[1] + r[2], r[2] + r[3], r[3] + r[0]];
        let lens = [w, h, w, h];
        let f = sums
            .iter()
            .zip(lens)
            .filter(|(s, _)| **s > 0.0)
            .map(|(s, l)| l / s)
            .fold(1.0f32, f32::min);
        if f < 1.0 {
            r.iter_mut().for_each(|v| *v *= f);
        }
        r
    }

    /// True if its children are clipped to its rounded bounds: by its
    /// `overflow`, its kind, or a shared element's move
    /// ([`nsh_core::transition::Live::clips_content`]).
    pub(crate) fn clips(&self) -> bool {
        self.clips_at(false)
    }

    /// [`ViewState::clips`], or whether it does at `rest`: a running move may
    /// clip only until it ends.
    #[inline]
    pub(crate) fn clips_at(&self, rest: bool) -> bool {
        self.style.overflow_hidden
            || matches!(
                self.kind,
                ViewKind::Scroll | ViewKind::Image | ViewKind::Stack | ViewKind::Input
            )
            || (!rest && self.live.as_ref().is_some_and(|l| l.clips_content()))
    }

    /// While a shared element's move scales its children
    /// ([`nsh_core::transition::Live::content_scale`]): their scale and
    /// where their top left corner goes, at its current frame.
    pub(crate) fn content_scale(&self) -> Option<(f32, nsh_core::geometry::Point<Points>)> {
        self.live.as_ref()?.content_scale(self.frame.size)
    }

    /// Its transform (static entries, overridden by animated ones) around
    /// its transform origin, or `None` when it has none.
    pub(crate) fn transform(&self) -> Option<Mat4> {
        let extra = self.live.as_ref().and_then(|l| l.extra());
        self.transform_of(&self.style, self.frame.size, extra)
    }

    /// The frame it has once a running layout animation ends.
    pub(crate) fn resting_frame(&self) -> nsh_core::Bounds<Points> {
        let target = self.live.as_ref().and_then(|l| l.frame_target());
        target.unwrap_or(self.frame)
    }

    /// Its frame, shift and transform once what moves it ends: a transition, a
    /// layout animation, appearing, a page or a modal on its way (their
    /// shift). A bound value counts as it is now.
    fn resting_place(&self) -> (nsh_core::Bounds<Points>, (f32, f32), Option<Mat4>) {
        let frame = self.resting_frame();
        let shift = match self.kind {
            ViewKind::Screen | ViewKind::Modal => (0.0, 0.0),
            _ => self.shift,
        };
        let own = self.transform_of(self.resting_style(), frame.size, None);
        (frame, shift, own)
    }

    /// Whether its frame alone says where it is: no transform (bound values
    /// only change entries it has), shift or motion.
    fn only_placed(&self) -> bool {
        self.live.is_none() && self.shift == (0.0, 0.0) && self.style.transform.ops().is_empty()
    }

    /// Its style once a running transition ends.
    fn resting_style(&self) -> &ViewStyle {
        let target = self.live.as_ref().and_then(|l| l.style_target());
        target.unwrap_or(&self.style)
    }

    /// Whether `style`, about to be its style, clips or comes to rest
    /// elsewhere than the one it has or is on its way to.
    pub(crate) fn rests_elsewhere(&self, style: &ViewStyle) -> bool {
        let old = self.resting_style();
        old.overflow_hidden != style.overflow_hidden
            || old.transform != style.transform
            || (!style.transform.ops().is_empty() && old.transform_origin != style.transform_origin)
    }

    /// Whether a new frame at rest, `to` after `from`, may move what is in
    /// sight of what it holds. A new size alone does where it clips, scrolls
    /// or has a transform: not in a column that grows with its last row.
    pub(crate) fn moves_bars(
        &self,
        from: nsh_core::Bounds<Points>,
        to: nsh_core::Bounds<Points>,
    ) -> bool {
        from.origin != to.origin || self.clips() || !self.resting_style().transform.ops().is_empty()
    }

    fn size_at(&self, rest: bool) -> Size<Points> {
        if rest {
            self.resting_frame().size
        } else {
            self.frame.size
        }
    }

    /// The transform `style` gives a view of `size`, its bound entries as
    /// they are now, with `extra` added.
    fn transform_of(
        &self,
        style: &ViewStyle,
        size: Size<Points>,
        extra: Option<nsh_core::transition::Extra>,
    ) -> Option<Mat4> {
        let t = &style.transform;
        let animated = || self.anim.transform.iter().any(Option::is_some);
        if extra.is_none() && (t.ops().is_empty() || (!animated() && t.is_identity())) {
            return None;
        }
        let (w, h) = (size.width.0, size.height.0);
        let o = style.transform_origin;
        let at = |l: nsh_core::geometry::DefiniteLength, side: f32| {
            l.to_points(
                nsh_core::geometry::AbsoluteLength::Points(Points(side)),
                nsh_core::geometry::REM_SIZE,
            )
            .0
        };
        let (ox, oy, oz) = (at(o.x, w), at(o.y, h), o.z.0);
        let mut m = Mat4::new().translate_3d(ox, oy, oz);
        for op in t.animated_ops(&self.anim.transform) {
            let v = op.value;
            m = match op.kind {
                TransformKind::TranslateX => m.translate(v, 0.0),
                TransformKind::TranslateY => m.translate(0.0, v),
                TransformKind::TranslateXFraction => m.translate(v * w, 0.0),
                TransformKind::TranslateYFraction => m.translate(0.0, v * h),
                TransformKind::Scale => m.scale(v, v),
                TransformKind::ScaleX => m.scale(v, 1.0),
                TransformKind::ScaleY => m.scale(1.0, v),
                TransformKind::Rotate => m.rotate(v),
                TransformKind::RotateX => m.rotate_x(v),
                TransformKind::RotateY => m.rotate_y(v),
                TransformKind::SkewX => m.skew(v, 0.0),
                TransformKind::SkewY => m.skew(0.0, v),
                TransformKind::Perspective => m.perspective(v),
            };
        }
        if let Some(extra) = extra {
            m = crate::transition::apply_extra(extra, m, h);
        }
        Some(m.translate_3d(-ox, -oy, -oz))
    }

    /// Where a child at `frame` (with its `shift`) goes in this view's
    /// coordinates: its frame's origin, less the scroll offset, mirrored in
    /// a right-to-left list; in a zoomed scroll view, where its zoomed
    /// origin shows ([`ViewState::child_scale`]).
    pub(crate) fn child_origin(
        &self,
        frame: nsh_core::Bounds<Points>,
        shift: (f32, f32),
    ) -> (f32, f32) {
        self.child_origin_in(self.frame.size, frame, shift)
    }

    /// [`ViewState::child_origin`] were this view of `size`.
    fn child_origin_in(
        &self,
        size: Size<Points>,
        frame: nsh_core::Bounds<Points>,
        shift: (f32, f32),
    ) -> (f32, f32) {
        if let Some(s) = self.scroll.as_ref().filter(|s| s.zooms() || s.zoom != 1.0) {
            let at = nsh_core::geometry::point(
                frame.origin.x + Points(shift.0),
                frame.origin.y + Points(shift.1),
            );
            let p = s.to_viewport(size, at);
            return (p.x.0, p.y.0);
        }
        let (sx, sy) = self.scroll.as_ref().map_or((0.0, 0.0), |s| {
            let o = s.origin();
            (o.x.0, o.y.0)
        });
        let mut x = frame.origin.x.0 - sx + shift.0;
        if self.scroll.as_ref().is_some_and(|s| s.mirrored) {
            x = size.width.0 - x - frame.size.width.0;
        }
        (x, frame.origin.y.0 - sy + shift.1)
    }

    /// How much the children are scaled: a zoomed scroll view's zoom, 1
    /// for any other view.
    pub(crate) fn child_scale(&self) -> f32 {
        self.scroll.as_ref().map_or(1.0, |s| s.zoom)
    }

    /// The transform from `child`'s coordinates to this view's: its
    /// transform, the zoom ([`ViewState::child_scale`]) and its place
    /// ([`ViewState::child_origin`]).
    pub(crate) fn child_matrix(&self, child: &ViewState) -> Mat4 {
        let (x, y) = self.child_origin(child.frame, child.shift);
        let mut local = Mat4::new().translate(x, y);
        let z = self.child_scale();
        if z != 1.0 {
            local = local.scale(z, z);
        }
        let m = match child.transform() {
            Some(t) => Mat4::mul(&t, &local),
            None => local,
        };
        self.scale_content(m)
    }

    /// [`ViewState::child_matrix`], or at `rest` the one once what moves the
    /// child or this view ends: `Err` with the move of a child that is only
    /// placed.
    fn child_place(&self, child: &ViewState, rest: bool) -> Result<Mat4, (f32, f32)> {
        let (f, shift, own) = if rest {
            child.resting_place()
        } else {
            (child.frame, child.shift, child.transform())
        };
        let (x, y) = self.child_origin_in(self.size_at(rest), f, shift);
        let z = self.child_scale();
        let scales = !rest && self.live.is_some();
        if z == 1.0 && own.is_none() && !scales {
            return Err((x, y));
        }
        let local = Mat4::new().translate(x, y).scale(z, z);
        let m = match own {
            Some(t) => Mat4::mul(&t, &local),
            None => local,
        };
        Ok(if scales { self.scale_content(m) } else { m })
    }

    /// `m`, a child's transform into its coordinates, then the scale a
    /// shared element's move draws its children at ([`Self::content_scale`]):
    /// drawing and hit testing both go through it.
    pub(crate) fn scale_content(&self, m: Mat4) -> Mat4 {
        match self.content_scale() {
            Some((k, at)) => m.then(&Mat4::new().translate(at.x.0, at.y.0).scale(k, k)),
            None => m,
        }
    }
}

/// Called when a view of the tree changed: the root's surface draws again.
pub(crate) type Invalidate = Rc<dyn Fn()>;

/// One built-in bar off its edge in [`Node::scrolls`].
const BAR_OFF: u64 = 1 << 32;

struct Node {
    state: RefCell<ViewState>,
    parent: RefCell<Weak<Node>>,
    children: RefCell<Vec<NshView>>,
    /// Set on a surface's root only.
    invalidate: RefCell<Option<Invalidate>>,
    /// Scroll views in this subtree, including this view. Nested bars
    /// follow a parent that scrolled without walking the other children.
    /// In the upper half ([`BAR_OFF`]) those whose built-in bar is off its
    /// edge.
    scrolls: Cell<u64>,
}

impl Node {
    /// The node it is in, without a reference of its own to it: a look up the
    /// tree takes none at each step.
    ///
    /// # Safety
    ///
    /// No view may be put in the tree, taken out of it or let go while the
    /// result is used.
    #[inline]
    unsafe fn parent(&self) -> Option<&Node> {
        let parent = self.parent.borrow();
        // SAFETY: the count says that something owns the parent, and by the
        // contract above it still does while the result is used.
        (parent.strong_count() != 0).then(|| unsafe { &*parent.as_ptr() })
    }

    /// Reads what redraws the surface it is in: its outermost node has it.
    /// `read` must not change the tree.
    fn with_invalidate<R>(&self, read: impl FnOnce(&Option<Invalidate>) -> R) -> R {
        let mut node = self;
        // SAFETY: only links are read on the way, and `read`, which gets no
        // view, does not change the tree.
        while let Some(parent) = unsafe { node.parent() } {
            node = parent;
        }
        read(&node.invalidate.borrow())
    }
}

thread_local! {
    /// Monotonic epoch bumped whenever any view state, tree link, or drawn
    /// content changes, used by [`crate::access`] to reuse cached AccessKit
    /// trees across unchanged frames.
    static A11Y_EPOCH: Cell<u64> = const { Cell::new(0) };
}

/// Current accessibility invalidation epoch.
pub(crate) fn a11y_epoch() -> u64 {
    A11Y_EPOCH.with(Cell::get)
}

/// Bumps [`a11y_epoch`].
pub(crate) fn bump_a11y_epoch() {
    A11Y_EPOCH.with(|e| e.set(e.get().wrapping_add(1)));
}

/// The parent of the views a batch placed last ([`NshView::moved_beside`]).
#[derive(Default)]
pub(crate) struct Placed {
    /// Its address, 0 for none.
    parent: usize,
    /// [`NshView::scrolls_across`] of its views, once asked.
    scrolls: Option<Option<bool>>,
    /// [`NshView::sight_of_children`] of the parent, once asked.
    sight: Option<Option<Edges>>,
}

impl Placed {
    /// Whether every bar in `view`, just placed `from` one frame `to` another,
    /// stays at the edge of its scroll view: it is there, and that side of
    /// `view` is in sight, or nothing of `view` is. A row that only goes on
    /// along the scroll view it is in needs only the first: its bars are
    /// placed as that scrolls.
    #[inline]
    pub(crate) fn keeps_bars(
        &mut self,
        view: &NshView,
        from: Bounds<Points>,
        to: Bounds<Points>,
    ) -> bool {
        if from.size != to.size {
            return false;
        }
        let across = *self.scrolls.get_or_insert_with(|| view.scrolls_across());
        if across.is_some_and(|across| {
            if across {
                from.origin.y == to.origin.y
            } else {
                from.origin.x == to.origin.x
            }
        }) {
            // One that is off would be left hanging over the content.
            return view.0.scrolls.get() < BAR_OFF;
        }
        self.has_bars_at_edge(view, to)
    }

    /// [`Placed::keeps_bars`] of a view that goes anywhere else.
    #[inline(never)]
    fn has_bars_at_edge(&mut self, view: &NshView, to: Bounds<Points>) -> bool {
        let Some((right, bottom)) = view.bars_at() else {
            return false;
        };
        if !right && !bottom {
            return true;
        }
        let sight = self
            .sight
            .get_or_insert_with(|| view.parent_view()?.sight_of_children());
        sight.is_some_and(|[left, top, sight_right, sight_bottom]| {
            let (x, y) = (to.origin.x.0, to.origin.y.0);
            let (end, foot) = (x + to.size.width.0, y + to.size.height.0);
            let hidden = x >= sight_right || y >= sight_bottom || end <= left || foot <= top;
            hidden || ((!right || end <= sight_right) && (!bottom || foot <= sight_bottom))
        })
    }
}

/// Left, top, right and bottom.
type Edges = [f32; 4];

/// The view of one node (a cheap, reference-counted handle).
#[derive(Clone)]
pub(crate) struct NshView(Rc<Node>);

impl PartialEq for NshView {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for NshView {}

impl std::fmt::Debug for NshView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0.state.try_borrow() {
            Ok(s) => write!(f, "NshView({} {:?})", s.id, s.kind),
            Err(_) => f.write_str("NshView(..)"),
        }
    }
}

impl NshView {
    /// Stable pointer identity of this view's node for O(1) deduplication
    /// without borrowing [`ViewState`].
    pub(crate) fn ptr_id(&self) -> usize {
        Rc::as_ptr(&self.0) as usize
    }

    /// A new, detached view of node `id`.
    pub(crate) fn new(id: NodeId, kind: ViewKind) -> Self {
        NshView(Rc::new(Node {
            state: RefCell::new(ViewState::new(id, kind)),
            parent: RefCell::new(Weak::new()),
            children: RefCell::new(Vec::new()),
            invalidate: RefCell::new(None),
            scrolls: Cell::new(u64::from(kind == ViewKind::Scroll)),
        }))
    }

    /// Its state.
    pub(crate) fn state(&self) -> Ref<'_, ViewState> {
        self.0.state.borrow()
    }

    /// Its state, to change. Call [`NshView::changed`] or
    /// [`NshView::moved`] afterwards.
    pub(crate) fn state_mut(&self) -> RefMut<'_, ViewState> {
        bump_a11y_epoch();
        self.0.state.borrow_mut()
    }

    /// Its state, if it is not borrowed mutably right now.
    pub(crate) fn try_state(&self) -> Option<Ref<'_, ViewState>> {
        self.0.state.try_borrow().ok()
    }

    /// Node id.
    pub(crate) fn id(&self) -> NodeId {
        self.state().id
    }

    /// Kind.
    pub(crate) fn kind(&self) -> ViewKind {
        self.state().kind
    }

    /// Makes this view a surface's root: changes anywhere in its tree call
    /// `invalidate`.
    pub(crate) fn set_invalidate(&self, invalidate: Invalidate) {
        *self.0.invalidate.borrow_mut() = Some(invalidate);
    }

    /// It is no longer a root of its own ([`NshView::set_invalidate`]).
    pub(crate) fn clear_invalidate(&self) {
        self.0.invalidate.borrow_mut().take();
    }

    /// Something it draws changed: its surface draws again (if it is in
    /// one).
    pub(crate) fn changed(&self) {
        bump_a11y_epoch();
        let invalidate = self.0.with_invalidate(Clone::clone);
        if let Some(f) = invalidate {
            f();
        }
    }

    /// Its frame, transform or shift changed.
    pub(crate) fn moved(&self) {
        self.changed();
    }

    /// [`NshView::moved`] of one of the views a batch places or restyles one
    /// after the other: those of one parent, as the rows of a list, ask for a
    /// frame once.
    pub(crate) fn moved_beside(&self, last: &mut Placed) {
        let parent = {
            let parent = self.0.parent.borrow();
            let inside = parent.strong_count() > 0;
            if inside { parent.as_ptr() as usize } else { 0 }
        };
        if parent != 0 && parent == last.parent {
            bump_a11y_epoch();
        } else {
            self.changed();
            *last = Placed {
                parent,
                ..Placed::default()
            };
        }
    }

    /// Whether the scroll view it is a row of, itself the parent or around a
    /// parent that clips nothing, scrolls across (`Some(true)`) or down; `None`
    /// for no row.
    fn scrolls_across(&self) -> Option<bool> {
        let across = |s: &ViewState| s.scroll.as_ref().map(|s| s.horizontal);
        let parent = self.0.parent.borrow().upgrade()?;
        let state = parent.state.borrow();
        if state.scroll.is_some() || state.clips() {
            return across(&state);
        }
        let around = parent.parent.borrow().upgrade()?;
        across(&around.state.borrow())
    }

    /// Whether built-in bars in this view are at the right edge of their
    /// scroll views, and whether some are at the bottom one. `None` when one
    /// was moved from there, or that is not easy to say: each scroll view in
    /// this one is a child that lies within it and holds no other. Nor are
    /// all children read of a view with many.
    #[inline]
    fn bars_at(&self) -> Option<(bool, bool)> {
        const MANY: u32 = 32;
        let s = self.state();
        let (mut right, mut bottom) = (false, false);
        let mut bar = |s: &ScrollState| {
            let any = s.sticky.iter().any(|c| c.pinned);
            right |= any && !s.horizontal;
            bottom |= any && s.horizontal;
            let at = s.bar_shift;
            any.then_some(at.x.0 == 0.0 && at.y.0 == 0.0)
        };
        let own = s.scroll.as_ref();
        if own.and_then(&mut bar) == Some(false) {
            return None;
        }
        let mut others = 0;
        for child in self.0.children.borrow().iter() {
            match child.scroll_count() {
                0 if others < MANY => {
                    others += 1;
                    continue;
                }
                1 if own.is_none() => {}
                _ => return None,
            }
            let c = child.state();
            let Some(at_edge) = bar(c.scroll.as_ref()?) else {
                continue;
            };
            let (at, size) = (c.frame.origin, c.frame.size);
            let within = (at.x.0 >= 0.0 && at.y.0 >= 0.0)
                && at.x.0 + size.width.0 <= s.frame.size.width.0
                && at.y.0 + size.height.0 <= s.frame.size.height.0;
            if !(at_edge && within && c.only_placed()) {
                return None;
            }
        }
        (!(right || bottom) || s.only_placed()).then_some((right, bottom))
    }

    /// True when it is in a tree with a surface (its root draws).
    pub(crate) fn attached(&self) -> bool {
        self.0.with_invalidate(Option::is_some)
    }

    /// The view's parent view, if it is attached to one.
    pub(crate) fn parent_view(&self) -> Option<NshView> {
        self.0.parent.borrow().upgrade().map(NshView)
    }

    /// Whether it is in another view.
    #[inline]
    pub(crate) fn has_parent(&self) -> bool {
        self.0.parent.borrow().strong_count() != 0
    }

    /// Whether `parent` is the view it is in.
    #[inline]
    pub(crate) fn is_in(&self, parent: &NshView) -> bool {
        std::ptr::eq(self.0.parent.borrow().as_ptr(), Rc::as_ptr(&parent.0))
    }

    /// The nearest view around it at whose state `f` breaks with true; none
    /// if it breaks with false first. `f` must not change the tree: it only
    /// gets the state of each, and those in [`crate::transition`] read it.
    pub(crate) fn find_around(
        &self,
        mut f: impl FnMut(&ViewState) -> ControlFlow<bool>,
    ) -> Option<NshView> {
        let mut node = &*self.0;
        // SAFETY: nothing here changes the tree, nor does `f` (above).
        while let Some(parent) = unsafe { node.parent() } {
            match f(&parent.state.borrow()) {
                ControlFlow::Continue(()) => node = parent,
                ControlFlow::Break(true) => return node.parent.borrow().upgrade().map(NshView),
                ControlFlow::Break(false) => return None,
            }
        }
        None
    }

    /// Its child views, bottom to top.
    pub(crate) fn child_views(&self) -> Vec<NshView> {
        self.0.children.borrow().clone()
    }

    /// Calls `f` with its children, bottom to top, without copying them
    /// (`f` must not change this view's children).
    pub(crate) fn with_children<R>(&self, f: impl FnOnce(&[NshView]) -> R) -> R {
        f(&self.0.children.borrow())
    }

    /// Moves every direct child matching `is_target` to the end of `self`'s
    /// child list in one O(N) pass, preserving the relative order of both
    /// matching and non-matching children. Does nothing when matching children
    /// are already a contiguous suffix.
    pub(crate) fn move_children_to_end(&self, mut is_target: impl FnMut(&NshView) -> bool) {
        let moved = {
            let mut children = self.0.children.borrow_mut();
            let mut first_target = None;
            let mut needs_reorder = false;
            for (i, child) in children.iter().enumerate() {
                if is_target(child) {
                    if first_target.is_none() {
                        first_target = Some(i);
                    }
                } else if first_target.is_some() {
                    needs_reorder = true;
                    break;
                }
            }
            if !needs_reorder {
                false
            } else {
                let start = first_target.unwrap();
                let mut targets = Vec::new();
                let mut write = start;
                for read in start..children.len() {
                    if is_target(&children[read]) {
                        targets.push(children[read].clone());
                    } else {
                        if write != read {
                            children.swap(write, read);
                        }
                        write += 1;
                    }
                }
                children.truncate(write);
                children.extend(targets);
                true
            }
        };
        if moved {
            self.changed();
        }
    }

    /// Calls `f` with its children in the order Tab and screen readers go
    /// through them: a scroll view's, and a list's in its parent's viewport
    /// (`ViewProps::screen_order`), as they are on screen (a list's
    /// recycled cells are not in their rows' order in the tree:
    /// [`nsh_core::scroll::reading_order`]; from the right where it is laid
    /// out so, `ViewProps::right_to_left`), any other view's bottom to top.
    pub(crate) fn with_children_in_reading_order<R>(&self, f: impl FnOnce(&[NshView]) -> R) -> R {
        let sorted = self.try_state().and_then(|s| {
            let axis = match &s.scroll {
                Some(scroll) if scroll.horizontal => nsh_core::geometry::Axis::Horizontal,
                Some(_) => nsh_core::geometry::Axis::Vertical,
                None => s.props.screen_order?,
            };
            if s.props.right_to_left {
                let mut placed: Vec<_> = self.with_children(|kids| {
                    let from_right = |v: &NshView| {
                        v.try_state().map_or_else(Default::default, |s| {
                            // The sum is rounded: `reading_order`.
                            let right = s.frame.right().0 + 196_608.0;
                            point(Points(-right), s.frame.origin.y)
                        })
                    };
                    kids.iter().map(|v| (from_right(v), v.clone())).collect()
                });
                nsh_core::scroll::reading_order(axis, &mut placed, |(at, _)| *at);
                return Some(placed.into_iter().map(|(_, v)| v).collect());
            }
            let mut kids = self.child_views();
            nsh_core::scroll::reading_order(axis, &mut kids, |v| {
                v.try_state()
                    .map_or_else(Default::default, |s| s.frame.origin)
            });
            Some(kids)
        });
        match sorted {
            Some(kids) => f(&kids),
            None => self.with_children(f),
        }
    }

    /// Inserts this view into `parent`, below `before` (on top when `None`
    /// or not a child of `parent`). Detaches it from its old parent first.
    pub(crate) fn insert_before(&self, parent: &NshView, before: Option<&NshView>) {
        bump_a11y_epoch();
        self.unparent();
        *self.0.parent.borrow_mut() = Rc::downgrade(&parent.0);
        let mut children = parent.0.children.borrow_mut();
        let at = before
            .and_then(|b| children.iter().position(|c| c == b))
            .unwrap_or(children.len());
        children.insert(at, self.clone());
        drop(children);
        parent.scrolls_changed(self.0.scrolls.get(), true);
    }

    /// Takes this view out of its parent.
    pub(crate) fn unparent(&self) {
        bump_a11y_epoch();
        let parent = self.0.parent.replace(Weak::new()).upgrade();
        if let Some(parent) = parent {
            let mut children = parent.children.borrow_mut();
            if let Some(at) = children.iter().position(|c| c == self) {
                children.remove(at);
            }
            drop(children);
            let parent = NshView(parent);
            parent.scrolls_changed(self.0.scrolls.get(), false);
        }
    }

    /// Takes `children` out of `self` in a single $O(N + K)$ pass and notifies
    /// the root once instead of once per removed child.
    pub(crate) fn unparent_children(&self, children: &[NshView]) {
        if children.is_empty() {
            return;
        }
        if children.len() == 1 {
            if children[0].is_in(self) {
                children[0].unparent();
            }
            return;
        }
        let mut removed = false;
        let mut removed_scrolls = 0u64;
        for child in children {
            if child.is_in(self) {
                removed = true;
                removed_scrolls += child.0.scrolls.get();
                child.0.parent.replace(Weak::new());
            }
        }
        if !removed {
            return;
        }
        self.0.children.borrow_mut().retain(|c| c.is_in(self));
        self.scrolls_changed(removed_scrolls, false);
    }

    /// Drops parent and child links on a detached view in $O(1)$ (used by
    /// `Mounter::clear`).
    pub(crate) fn clear_detached_links(&self) {
        bump_a11y_epoch();
        self.0.parent.replace(Weak::new());
        self.0.children.borrow_mut().clear();
        if let Some(s) = &mut self.0.state.borrow_mut().scroll {
            s.bar_shift = Default::default();
        }
        self.0
            .scrolls
            .set(u64::from(self.kind() == ViewKind::Scroll));
    }

    /// The built-in bar of this scroll view goes off its edge, or back.
    pub(crate) fn bar_goes_off(&self, off: bool) {
        self.scrolls_changed(BAR_OFF, off);
    }

    /// [`NshView::changed`] as views with `count` scroll views in them
    /// ([`Node::scrolls`]) come into this view (`attached`) or leave it: every
    /// view up to the root counts them.
    fn scrolls_changed(&self, count: u64, attached: bool) {
        if count == 0 {
            return self.changed();
        }
        bump_a11y_epoch();
        let mut node = &*self.0;
        loop {
            let current = node.scrolls.get();
            debug_assert!(attached || current >= count);
            node.scrolls.set(if attached {
                current + count
            } else {
                current.saturating_sub(count)
            });
            // SAFETY: only counts are written on the way, not the tree.
            match unsafe { node.parent() } {
                Some(parent) => node = parent,
                None => break,
            }
        }
        let invalidate = node.invalidate.borrow().clone();
        if let Some(f) = invalidate {
            f();
        }
    }

    /// Scroll views in this subtree, including this view.
    #[inline]
    pub(crate) fn scroll_count(&self) -> u32 {
        self.0.scrolls.get() as u32
    }

    /// Hosts `item` at `rect` (or moves it there).
    pub(crate) fn set_native(&self, item: &Rc<dyn Hosted>, rect: nsh_core::Bounds<Points>) {
        {
            let mut s = self.state_mut();
            match s.natives.iter_mut().find(|n| Rc::ptr_eq(&n.item, item)) {
                Some(n) => n.rect = rect,
                None => s.natives.push(Native {
                    item: item.clone(),
                    rect,
                }),
            }
        }
        self.changed();
    }

    /// Stops hosting `item`.
    pub(crate) fn remove_native(&self, item: &Rc<dyn Hosted>) {
        self.state_mut()
            .natives
            .retain(|n| !Rc::ptr_eq(&n.item, item));
        item.placed(None);
        self.changed();
    }

    /// The transform from this view's coordinates to its root's (the
    /// window's content, points), or `None` when it is not attached.
    pub(crate) fn to_root(&self) -> Option<Mat4> {
        let mut m = Mat4::new();
        let mut view = self.clone();
        loop {
            let parent = view.parent_view();
            let s = view.state();
            let Some(parent) = parent else {
                drop(s);
                return self.attached_root(&view).then_some(m);
            };
            let local = parent.state().child_matrix(&s);
            drop(s);
            m = Mat4::mul(&m, &local);
            view = parent;
        }
    }

    /// The part of this view (its coordinates, an axis-aligned box) that
    /// the views clipping around it leave in sight: where a scroll view
    /// taller or wider than the scroll view it is in draws its indicator
    /// ([`ScrollState::thumb_within`]), so its bar stays in view. Its own
    /// bounds when nothing clips it.
    pub(crate) fn visible_bounds(&self) -> Bounds<Points> {
        self.visible_part(false)
    }

    /// [`NshView::visible_bounds`] with every view around it where it comes
    /// to rest, so a built-in bar placed while a page slides in is in its
    /// place when that ends.
    pub(crate) fn resting_visible_bounds(&self) -> Bounds<Points> {
        self.visible_part(true)
    }

    fn visible_part(&self, rest: bool) -> Bounds<Points> {
        let size = self.state().size_at(rest);
        let full = [0.0, 0.0, size.width.0, size.height.0];
        let [left, top, right, bottom] = self.in_sight(full, rest).unwrap_or(full);
        Bounds::new(
            nsh_core::geometry::point(Points(left), Points(top)),
            nsh_core::geometry::size(
                Points((right - left).max(0.0)),
                Points((bottom - top).max(0.0)),
            ),
        )
    }

    /// What of its plane will be in sight, for the frames of its children;
    /// `None` where they are not only placed. A size that clips nothing does
    /// not count: it may still change in the same batch.
    fn sight_of_children(&self) -> Option<Edges> {
        let (part, by) = {
            let s = self.state();
            let by = match &s.scroll {
                Some(scroll) if scroll.zooms() || scroll.zoom != 1.0 || scroll.mirrored => {
                    return None;
                }
                _ => s.child_origin_in(Size::default(), Bounds::default(), (0.0, 0.0)),
            };
            let part = if s.clips_at(true) {
                let size = s.size_at(true);
                [0.0, 0.0, size.width.0, size.height.0]
            } else {
                [f32::MIN, f32::MIN, f32::MAX, f32::MAX]
            };
            (part, by)
        };
        let [left, top, right, bottom] = self.in_sight(part, true)?;
        Some([left - by.0, top - by.1, right - by.0, bottom - by.1])
    }

    /// What the views around it leave of `part` of this view, or `None` when
    /// a transform cannot be undone.
    fn in_sight(&self, part: Edges, rest: bool) -> Option<Edges> {
        let [mut left, mut top, mut right, mut bottom] = part;
        // This view's coordinates to `view`'s: `at` alone while the views are
        // only placed, `turned` from the first with a transform or zoom.
        let mut at = (0.0f32, 0.0f32);
        let mut turned: Option<Mat4> = None;
        let mut view = self.clone();
        while let Some(parent) = view.parent_view() {
            let (local, clip) = {
                let (p, c) = (parent.state(), view.state());
                let clip = p.clips_at(rest).then(|| p.size_at(rest));
                (p.child_place(&c, rest), clip)
            };
            match (local, &mut turned) {
                (Err((x, y)), None) => at = (at.0 + x, at.1 + y),
                (Err((x, y)), Some(m)) => *m = Mat4::mul(m, &Mat4::new().translate(x, y)),
                (Ok(local), m) => {
                    let inner = m.take().unwrap_or(Mat4::new().translate(at.0, at.1));
                    *m = Some(Mat4::mul(&inner, &local));
                }
            }
            if let Some(clip) = clip {
                let (w, h) = (clip.width.0, clip.height.0);
                let (mut min, mut max) = ((-at.0, -at.1), (w - at.0, h - at.1));
                if let Some(m) = &turned {
                    min = (f32::MAX, f32::MAX);
                    max = (f32::MIN, f32::MIN);
                    for (cx, cy) in [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)] {
                        let (x, y) = m.unproject(cx, cy)?;
                        min = (min.0.min(x), min.1.min(y));
                        max = (max.0.max(x), max.1.max(y));
                    }
                }
                left = left.max(min.0);
                top = top.max(min.1);
                right = right.min(max.0);
                bottom = bottom.min(max.1);
            }
            view = parent;
        }
        Some([left, top, right, bottom])
    }

    fn attached_root(&self, root: &NshView) -> bool {
        root.0.invalidate.borrow().is_some()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn unparent_children_detaches_in_one_pass_and_notifies_once() {
        let root = NshView::new(0, ViewKind::View);
        let parent = NshView::new(1, ViewKind::View);
        parent.insert_before(&root, None);

        let invalidations = Rc::new(Cell::new(0usize));
        let inv = invalidations.clone();
        root.set_invalidate(Rc::new(move || inv.set(inv.get() + 1)));

        let mut kids = Vec::new();
        for i in 0..50u32 {
            let child = NshView::new(10 + i, ViewKind::View);
            child.insert_before(&parent, None);
            kids.push(child);
        }
        let kept = NshView::new(999, ViewKind::View);
        kept.insert_before(&parent, None);
        invalidations.set(0);

        let epoch_before = a11y_epoch();
        parent.unparent_children(&kids);
        assert_ne!(a11y_epoch(), epoch_before);

        assert_eq!(parent.child_views(), vec![kept]);
        for child in &kids {
            assert!(child.parent_view().is_none());
        }
        assert_eq!(invalidations.get(), 1);

        let epoch_before_clear = a11y_epoch();
        parent.clear_detached_links();
        assert_ne!(a11y_epoch(), epoch_before_clear);
    }

    #[test]
    #[ignore = "micro-benchmark; run with --ignored --nocapture"]
    fn bench_gpui_bulk_unparent() {
        let n = 4_000u32;
        let setup = || {
            let root = NshView::new(0, ViewKind::View);
            let mut cur = root.clone();
            for d in 1..8u32 {
                let next = NshView::new(d, ViewKind::View);
                next.insert_before(&cur, None);
                cur = next;
            }
            let invalidations = Rc::new(Cell::new(0usize));
            let inv = invalidations.clone();
            root.set_invalidate(Rc::new(move || inv.set(inv.get() + 1)));
            let mut kids = Vec::with_capacity(n as usize);
            for i in 0..n {
                let c = NshView::new(100 + i, ViewKind::View);
                c.insert_before(&cur, None);
                kids.push(c);
            }
            invalidations.set(0);
            (root, cur, kids, invalidations)
        };

        let (_r1, p1, kids1, inv1) = setup();
        let t0 = std::time::Instant::now();
        for c in &kids1 {
            c.unparent();
        }
        let before = t0.elapsed();
        assert!(p1.child_views().is_empty());
        assert_eq!(inv1.get(), n as usize);

        let (_r2, p2, kids2, inv2) = setup();
        let t1 = std::time::Instant::now();
        p2.unparent_children(&kids2);
        let after = t1.elapsed();
        assert!(p2.child_views().is_empty());
        assert_eq!(inv2.get(), 1);

        println!(
            "GPUI bulk unparent (N={n}, depth=8): before={before:?}, after={after:?}, speedup={:.1}x",
            before.as_secs_f64() / after.as_secs_f64()
        );
    }

    #[test]
    fn scroll_count_tracks_attach_reparent_detach_and_bulk_unparent() {
        let root = NshView::new(0, ViewKind::View);
        let outer = NshView::new(1, ViewKind::Scroll);
        let branch = NshView::new(2, ViewKind::View);
        let inner = NshView::new(3, ViewKind::Scroll);
        let sibling = NshView::new(4, ViewKind::Scroll);
        let leaf = NshView::new(5, ViewKind::View);

        assert_eq!(root.scroll_count(), 0);
        assert_eq!(outer.scroll_count(), 1);
        assert_eq!(inner.scroll_count(), 1);

        inner.insert_before(&branch, None);
        leaf.insert_before(&branch, None);
        assert_eq!(branch.scroll_count(), 1);

        outer.insert_before(&root, None);
        branch.insert_before(&outer, None);
        sibling.insert_before(&outer, None);
        assert_eq!(outer.scroll_count(), 3);
        assert_eq!(root.scroll_count(), 3);

        // Reparent a subtree carrying a nested scroll view.
        let other = NshView::new(6, ViewKind::View);
        other.insert_before(&root, None);
        branch.insert_before(&other, None);
        assert_eq!(outer.scroll_count(), 2);
        assert_eq!(other.scroll_count(), 1);
        assert_eq!(root.scroll_count(), 3);

        // Bulk unparent decrements ancestors once.
        outer.unparent_children(std::slice::from_ref(&sibling));
        assert_eq!(outer.scroll_count(), 1);
        assert_eq!(root.scroll_count(), 2);

        // Bulk unparent multiple children with nested scroll views.
        let extra1 = NshView::new(7, ViewKind::Scroll);
        let extra2 = NshView::new(8, ViewKind::Scroll);
        extra1.insert_before(&outer, None);
        extra2.insert_before(&outer, None);
        assert_eq!(outer.scroll_count(), 3);
        outer.unparent_children(&[extra1, extra2]);
        assert_eq!(outer.scroll_count(), 1);

        // Detaching a subtree clears ancestor counts; clear_detached_links
        // resets a detached node's count back to itself.
        branch.unparent();
        assert_eq!(other.scroll_count(), 0);
        assert_eq!(branch.scroll_count(), 1);
        branch.clear_detached_links();
        assert_eq!(branch.scroll_count(), 0);
        inner.clear_detached_links();
        assert_eq!(inner.scroll_count(), 1);
    }

    #[test]
    fn bars_off_their_edge_are_counted_up_to_the_root() {
        let new = NshView::new;
        let [root, other] = [0, 1].map(|id| new(id, ViewKind::View));
        let [a, b] = [2, 3].map(|id| new(id, ViewKind::Scroll));
        let off = |v: &NshView| v.0.scrolls.get() / BAR_OFF;
        other.insert_before(&root, None);
        a.insert_before(&root, None);
        b.bar_goes_off(true);
        b.insert_before(&other, None);
        a.bar_goes_off(true);
        assert_eq!([&root, &other, &a, &b].map(off), [2, 1, 1, 1]);
        assert_eq!(root.scroll_count(), 2, "counted apart");
        b.insert_before(&a, None);
        assert_eq!([&root, &other, &a].map(off), [2, 0, 2]);
        b.bar_goes_off(false);
        assert_eq!([&root, &a, &b].map(off), [1, 1, 0]);
        b.insert_before(&root, None);
        root.unparent_children(&[a, b]);
        assert_eq!((off(&root), root.scroll_count()), (0, 0));
    }

    #[test]
    #[ignore = "micro-benchmark; run with --ignored --nocapture"]
    fn bench_gpui_nested_scroll_walk() {
        fn walk_all(view: &NshView, hits: &mut usize) {
            for child in view.child_views() {
                if child.state().scroll.is_some() {
                    *hits += 1;
                }
                walk_all(&child, hits);
            }
        }
        fn walk_pruned(view: &NshView, hits: &mut usize) {
            if view.scroll_count() <= u32::from(view.state().scroll.is_some()) {
                return;
            }
            view.with_children(|children| {
                for child in children {
                    let nested = child.scroll_count();
                    if nested == 0 {
                        continue;
                    }
                    let itself = u32::from(child.state().scroll.is_some());
                    if itself != 0 {
                        *hits += 1;
                    }
                    if nested > itself {
                        walk_pruned(child, hits);
                    }
                }
            });
        }

        const ROWS: u32 = 10_000;
        const FRAMES: usize = 200;

        // 1. Long list (10k rows, no nested scroll).
        let list = NshView::new(0, ViewKind::Scroll);
        for i in 0..ROWS {
            let row = NshView::new(10 + i * 2, ViewKind::View);
            let label = NshView::new(11 + i * 2, ViewKind::Text);
            label.insert_before(&row, None);
            row.insert_before(&list, None);
        }

        // 2. Long Editor (vertical scroll containing a gutter of 10k line
        //    numbers and a horizontal scroll holding 10k code lines).
        let editor = NshView::new(1, ViewKind::Scroll);
        let row_wrap = NshView::new(2, ViewKind::View);
        row_wrap.insert_before(&editor, None);
        let gutter = NshView::new(3, ViewKind::View);
        gutter.insert_before(&row_wrap, None);
        let horiz = NshView::new(4, ViewKind::Scroll);
        horiz.insert_before(&row_wrap, None);
        for i in 0..ROWS {
            let num = NshView::new(100_000 + i, ViewKind::Text);
            num.insert_before(&gutter, None);
            let line = NshView::new(200_000 + i, ViewKind::Text);
            line.insert_before(&horiz, None);
        }

        for (name, root, expected) in [("list_10k", &list, 0), ("editor_10k", &editor, 1)] {
            let mut hits_before = 0usize;
            let t0 = std::time::Instant::now();
            for _ in 0..FRAMES {
                walk_all(root, &mut hits_before);
            }
            let before = t0.elapsed();
            assert_eq!(hits_before, expected * FRAMES);

            let mut hits_after = 0usize;
            let t1 = std::time::Instant::now();
            for _ in 0..FRAMES {
                walk_pruned(root, &mut hits_after);
            }
            let after = t1.elapsed();
            assert_eq!(hits_after, expected * FRAMES);

            println!(
                "GPUI {name} ({FRAMES} frames): before={:.2} µs/frame, after={:.3} µs/frame, speedup={:.1}x",
                before.as_secs_f64() * 1e6 / FRAMES as f64,
                after.as_secs_f64() * 1e6 / FRAMES as f64,
                before.as_secs_f64() / after.as_secs_f64().max(1e-12)
            );
        }
    }
}
