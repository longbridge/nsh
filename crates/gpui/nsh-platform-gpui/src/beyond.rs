//! Anchored overlays shown past the edges of an embedded surface
//! ([`nsh_core::ViewProps::beyond_root`]): a `Popover`, a menu, a select's
//! list or a field's suggestions opened by an app that an embedding host
//! gives only part of its window (a panel, a sidebar) is placed in the
//! whole window, as the host's own popovers are, instead of being squeezed
//! into the surface and pushed over its anchor.
//!
//! The surface element tells the core the window's viewport in the root
//! view's coordinates ([`nsh_core::Core::set_overlay_area`], the web's
//! `overlays: "viewport"`) while the surface does not fill its window
//! ([`room`]); filling it, the root view is the window and nothing changes.
//! The core places the root view's anchored overlays in that area and marks
//! them `beyond_root`; their views stay children of the root view, at their
//! frames in its coordinates, past its edges: picking ([`crate::input`]),
//! focus, the keyboard and accessibility go on as for any view.
//!
//! Only the drawing moves: the surface's pass leaves them out
//! (`DrawCx::skip_beyond`) and a GPUI deferred draw ([`Layer`], over
//! everything the window draws, without the surface's content mask) draws
//! them at their frames, puts a hitbox on each (a press on one is the
//! surface's: [`hovered_at`], read by [`crate::events`]) and takes the
//! cursor over them. A press elsewhere in the window, outside the surface
//! and its overlays, is beyond the root view: the overlays watching presses
//! hear `onPressOutside` ([`nsh_engine::EngineControl::press_beyond_root`]),
//! as a press in the root view outside them. The app's windows of its own
//! ([`crate::window`]) keep their overlays inside them.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gpui::{
    App, AvailableSpace, Bounds, DispatchPhase, Element, ElementId, GlobalElementId, Hitbox,
    HitboxBehavior, InspectorElementId, IntoElement, LayoutId, MouseDownEvent, Pixels, Window,
    point, px,
};
use nsh_core::{Points, geometry};

use crate::{
    geom::Mat4,
    render::{DrawCx, draw_view, root_matrix},
    surface::Surface,
    view::{Hosted, NshView},
};

/// Hosted items a pass drew, with their bounds in the window, to be placed
/// once the frame's passes are done ([`Surface::items_placed`]).
pub(crate) type Drawn = Vec<(Rc<dyn Hosted>, Bounds<Pixels>)>;

/// GPUI's priority for the layer among deferred draws: over the host's
/// popovers of priority 0, as an app's menu opened last is.
const PRIORITY: usize = 1;

/// What a surface keeps between its element's prepaint, its paint, the
/// layer's and input.
#[derive(Default)]
pub(crate) struct State {
    /// The area last told to the engine, with the generation of that
    /// engine ([`Surface::generation`]): a new app is told again.
    told: Cell<Option<(u64, Option<[f32; 4]>)>>,
    /// The layer is drawn this frame: the surface's pass leaves the
    /// overlays out and hands its hosted items to the layer.
    pub(crate) deferred: Cell<bool>,
    /// The surface's own hitbox this frame.
    main: RefCell<Option<Hitbox>>,
    /// The overlays' hitboxes this frame (window coordinates), topmost
    /// last.
    hitboxes: RefCell<Vec<Hitbox>>,
    /// The hosted items the surface's pass drew, placed with the layer's.
    drawn: RefCell<Drawn>,
}

/// Whether `view` is an overlay the core placed beyond the root view.
pub(crate) fn shows_beyond(view: &NshView) -> bool {
    let s = view.state();
    s.props.beyond_root && s.props.overlay_anchor.is_some() && !s.style.hidden
}

/// The area the root view's overlays may take, in its coordinates (x, y,
/// width, height): the window's viewport while the surface, drawn at
/// `origin` with `size`, leaves part of it to the host; `None` while it
/// fills the window (the root view is the window).
pub(crate) fn room(origin: (f32, f32), size: (f32, f32), viewport: (f32, f32)) -> Option<[f32; 4]> {
    let near = |a: f32, b: f32| (a - b).abs() < 0.5;
    let fills = near(origin.0, 0.0)
        && near(origin.1, 0.0)
        && near(size.0, viewport.0)
        && near(size.1, viewport.1);
    (!fills).then_some([-origin.0, -origin.1, viewport.0, viewport.1])
}

/// The part of its window the surface shows in, in window coordinates: its
/// bounds as last drawn, less what the views around it clip. `None` before
/// its first frame.
#[cfg(feature = "dev")]
pub(crate) fn surface_area(surface: &Surface) -> Option<Bounds<Pixels>> {
    let main = surface.beyond.main.borrow();
    let hitbox = main.as_ref()?;
    Some(hitbox.bounds.intersect(&hitbox.content_mask.bounds))
}

/// In the surface element's prepaint, its bounds and hitbox known: tells
/// the core the area, and defers the layer when overlays show beyond the
/// root view.
pub(crate) fn prepaint(
    surface: &Rc<Surface>,
    bounds: Bounds<Pixels>,
    hitbox: &Hitbox,
    window: &mut Window,
    cx: &mut App,
) {
    let viewport = window.viewport_size();
    let area = room(
        (f32::from(bounds.origin.x), f32::from(bounds.origin.y)),
        (f32::from(bounds.size.width), f32::from(bounds.size.height)),
        (f32::from(viewport.width), f32::from(viewport.height)),
    );
    tell(surface, area);
    surface.beyond.hitboxes.borrow_mut().clear();
    *surface.beyond.main.borrow_mut() = Some(hitbox.clone());
    // Only an embedded surface has overlays beyond its root view: a full
    // window's pass looks at nothing more. Only the root view's direct
    // children are looked at: the core mounts every anchored overlay there,
    // and only those get `beyond_root`.
    let views: Vec<NshView> = match area {
        Some(_) => surface.root.with_children(|children| {
            children
                .iter()
                .filter(|c| shows_beyond(c))
                .cloned()
                .collect()
        }),
        None => Vec::new(),
    };
    surface.beyond.deferred.set(!views.is_empty());
    if views.is_empty() {
        return;
    }
    // A deferred draw is prepainted where it is drawn, never laid out
    // there: it is laid out now (it takes no room, its views are drawn at
    // their own frames).
    let mut layer = Layer {
        surface: surface.clone(),
        views,
    }
    .into_any_element();
    layer.layout_as_root(AvailableSpace::min_size(), window, cx);
    window.defer_draw(layer, point(px(0.0), px(0.0)), PRIORITY, None);
}

/// Tells the running engine `area` when it changed or the engine is new.
fn tell(surface: &Surface, area: Option<[f32; 4]>) {
    if !surface.running() {
        return;
    }
    let now = (surface.generation(), area);
    if surface.beyond.told.get() == Some(now) {
        return;
    }
    surface.beyond.told.set(Some(now));
    let area = area.map(|[x, y, w, h]| crate::geom::rect(x, y, w, h));
    surface.control(|c| c.set_overlay_area(area));
}

/// The surface's pass drew `drawn`: placed now, or with the layer's when it
/// is drawn this frame.
pub(crate) fn surface_drawn(surface: &Surface, drawn: Drawn) {
    if surface.beyond.deferred.get() {
        *surface.beyond.drawn.borrow_mut() = drawn;
    } else {
        surface.items_placed(drawn);
    }
}

/// Whether `position` (window coordinates) is on one of the overlays shown
/// beyond the root view this frame.
pub(crate) fn hovered_at(
    surface: &Surface,
    position: gpui::Point<Pixels>,
    window: &Window,
) -> bool {
    surface
        .beyond
        .hitboxes
        .borrow()
        .iter()
        .any(|h| h.is_hovered_at(position, window))
}

/// Whether a scroll over one of those overlays is the surface's.
pub(crate) fn should_handle_scroll(surface: &Surface, window: &Window) -> bool {
    surface
        .beyond
        .hitboxes
        .borrow()
        .iter()
        .any(|h| h.should_handle_scroll(window))
}

/// The transform of a child of the root view (window coordinates) and the
/// root's, as the surface's pass draws it.
fn child_world(surface: &Surface, view: &NshView) -> (Mat4, Mat4) {
    let root = root_matrix(&surface.root, surface.origin.get());
    let local = surface.root.state().child_matrix(&view.state());
    (root, local)
}

/// The deferred element drawing a surface's overlays shown beyond its root
/// view.
struct Layer {
    surface: Rc<Surface>,
    /// Those overlays, bottom to top.
    views: Vec<NshView>,
}

impl Element for Layer {
    type RequestLayoutState = ();
    type PrepaintState = Vec<Hitbox>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        // Drawn at the overlays' own frames: the layer takes no room.
        (window.request_layout(gpui::Style::default(), [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        let mut hitboxes = Vec::with_capacity(self.views.len());
        for view in &self.views {
            let (root, local) = child_world(&self.surface, view);
            let world = Mat4::mul(&local, &root);
            let (w, h) = {
                let s = view.state();
                (s.frame.size.width.0, s.frame.size.height.0)
            };
            let Some((x, y, w, h)) = world.bounds(0.0, 0.0, w, h) else {
                continue;
            };
            let bounds = Bounds::new(point(px(x), px(y)), gpui::size(px(w), px(h)));
            hitboxes.push(window.insert_hitbox(bounds, HitboxBehavior::BlockMouse));
        }
        self.surface
            .beyond
            .hitboxes
            .borrow_mut()
            .clone_from(&hitboxes);
        hitboxes
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _layout: &mut Self::RequestLayoutState,
        hitboxes: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let surface = self.surface.clone();
        let dark = crate::system::dark(&surface);
        let viewport = window.viewport_size();
        let clip = Bounds::new(point(px(0.0), px(0.0)), viewport);
        let mut drawn = std::mem::take(&mut *surface.beyond.drawn.borrow_mut());
        {
            let mut dcx = DrawCx::new(window, cx, clip, dark);
            for view in &self.views {
                let (root, local) = child_world(&surface, view);
                draw_view(&mut dcx, view, root, local);
            }
            drawn.append(&mut dcx.drawn);
        }
        surface.items_placed(drawn);
        // The cursor over an overlay is its view's.
        for hitbox in hitboxes.iter() {
            if hitbox.is_hovered(window) {
                let (x, y) = crate::events::root_point(&surface, window.mouse_position());
                let c = crate::input::cursor(&surface, x, y);
                surface.input.cursor.set(c);
                window.set_cursor_style(crate::events::cursor_style(c), hitbox);
            }
        }
        // A press elsewhere in the window, outside the surface and these
        // overlays, is beyond the root view. Heard in the capture phase:
        // the host's element under it may stop the bubble.
        let s = surface.clone();
        let mine = hitboxes.clone();
        let main = surface.beyond.main.borrow().clone();
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            let over = main
                .as_ref()
                .is_some_and(|h| h.is_hovered_at(e.position, window))
                || mine.iter().any(|h| h.is_hovered_at(e.position, window));
            if over {
                return;
            }
            let (x, y) = crate::events::root_point(&s, e.position);
            s.control(|c| c.press_beyond_root(geometry::point(Points(x), Points(y))));
            crate::rt::flush(cx);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::room;

    #[test]
    fn a_surface_filling_its_window_keeps_its_overlays() {
        assert_eq!(room((0.0, 0.0), (800.0, 600.0), (800.0, 600.0)), None);
        // Rounding of the layout is not a host's panel.
        assert_eq!(room((0.2, 0.0), (799.8, 600.0), (800.0, 600.0)), None);
    }

    #[test]
    fn an_embedded_surface_gives_its_overlays_the_window() {
        // A panel at (560, 400), 400 x 200, in a 1000 x 700 window: the
        // window's viewport in the root view's coordinates.
        assert_eq!(
            room((560.0, 400.0), (400.0, 200.0), (1000.0, 700.0)),
            Some([-560.0, -400.0, 1000.0, 700.0])
        );
        // At the window's origin but shorter than it (a bottom bar below).
        assert_eq!(
            room((0.0, 0.0), (1000.0, 600.0), (1000.0, 700.0)),
            Some([0.0, 0.0, 1000.0, 700.0])
        );
    }
}
