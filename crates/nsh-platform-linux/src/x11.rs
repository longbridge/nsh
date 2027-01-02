//! X11 helpers for capabilities GTK 4 omits: EWMH display work areas,
//! StatusNotifierItem click bounds, top-level window origins and placement,
//! and `_NET_WM_STATE` hints (`taskbar`, `level`, `workspaces`).
//!
//! Like [`crate::xtest`], `libX11.so.6` is loaded on demand via `dlopen` and
//! GDK's X11 entry points are looked up in the already-loaded GTK library, so
//! the crate links no X11 libraries. On Wayland (or any non-`GdkX11Display`),
//! [`X11::with`] returns `None` and every public helper is a no-op returning
//! `None`.
//!
//! Everything here runs on the GTK main thread, on GDK's own X11 connection.

use std::{
    cell::{OnceCell, RefCell},
    ffi::{CStr, c_char, c_int, c_long, c_uint, c_ulong, c_void},
    rc::{Rc, Weak},
};

use gtk4::{self as gtk, gdk, glib, prelude::*};
use nsh_core::{
    Bounds, NodeId, Point, Points, Size,
    desktop::{WindowAttributes, WindowLevel, Workspaces},
    geometry::{point, size},
};

use crate::surface::Surface;

type Display = c_void;
type Atom = c_ulong;
type XWindow = c_ulong;

const RTLD_NOW: c_int = 2;
const XA_ATOM: Atom = 4;
const XA_CARDINAL: Atom = 6;
const XA_WINDOW: Atom = 33;
const PROP_MODE_REPLACE: c_int = 0;
const REPARENT_NOTIFY: c_int = 21;
const CONFIGURE_NOTIFY: c_int = 22;
const PROPERTY_NOTIFY: c_int = 28;
const CLIENT_MESSAGE: c_int = 33;
const SUBSTRUCTURE_NOTIFY_MASK: c_long = 1 << 19;
const SUBSTRUCTURE_REDIRECT_MASK: c_long = 1 << 20;
const PROPERTY_CHANGE_MASK: c_long = 1 << 22;

const US_POSITION: c_long = 1 << 0;
const P_POSITION: c_long = 1 << 2;
const P_WIN_GRAVITY: c_long = 1 << 9;
const NORTH_WEST_GRAVITY: c_int = 1;
const NET_WM_STATE_REMOVE: c_long = 0;
const NET_WM_STATE_ADD: c_long = 1;

const PANEL_EDGE_TOLERANCE_PX: i32 = 8;
const MIN_TRAY_ICON_SIDE_PX: i32 = 16;
const MAX_TRAY_ICON_SIDE_PX: i32 = 48;
const FALLBACK_TRAY_ICON_SIDE_PT: f32 = 24.0;

/// A rectangle in root X11 pixel coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RectPx {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
}

impl RectPx {
    pub(crate) fn contains(self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.width && py >= self.y && py < self.y + self.height
    }
}

/// Panel margins reserved on each edge of a monitor, in X11 pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct StrutsPx {
    pub(crate) left: i32,
    pub(crate) right: i32,
    pub(crate) top: i32,
    pub(crate) bottom: i32,
}

/// Frame or client-side shadow extents around a window's surface, in X11 pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct FrameExtentsPx {
    pub(crate) left: i32,
    pub(crate) right: i32,
    pub(crate) top: i32,
    pub(crate) bottom: i32,
}

/// Converts a client window's root origin (`XTranslateCoordinates`) into the
/// visible outer frame origin in logical points, compensating for WM frame
/// decorations (`_NET_FRAME_EXTENTS`) and GTK client-side shadows
/// (`_GTK_FRAME_EXTENTS`).
pub(crate) fn visible_origin_from_client(
    client_px: (i32, i32),
    net: FrameExtentsPx,
    gtk: FrameExtentsPx,
    scale: f32,
) -> Point<Points> {
    let scale = scale.max(1.0);
    let vis_x = client_px.0 - net.left + gtk.left;
    let vis_y = client_px.1 - net.top + gtk.top;
    point(Points(vis_x as f32 / scale), Points(vis_y as f32 / scale))
}

/// Converts a desired visible outer frame origin in logical points into the
/// X11 move target in device pixels, compensating for GTK client-side shadows
/// (`_GTK_FRAME_EXTENTS`).
pub(crate) fn move_target_from_visible(
    origin: Point<Points>,
    gtk: FrameExtentsPx,
    scale: f32,
) -> (i32, i32) {
    let scale = scale.max(1.0);
    let x = (origin.x.0 * scale).round() as i32 - gtk.left;
    let y = (origin.y.0 * scale).round() as i32 - gtk.top;
    (x, y)
}

fn strut_has_margin(edges: &[i64]) -> bool {
    edges.iter().take(4).any(|&v| v > 0)
}

/// Resolves the panel struts affecting `monitor` from desktop window struts.
///
/// `_NET_WORKAREA` is a single desktop-wide rectangle, so it is used only as a
/// fallback when no window on the desktop declares a non-zero strut.
pub(crate) fn resolve_monitor_struts(
    monitor: RectPx,
    root_size: (i32, i32),
    partials: &[[i64; 12]],
    legacies: &[[i64; 4]],
    workarea: Option<RectPx>,
) -> StrutsPx {
    let mut struts = StrutsPx::default();
    let mut any_strut_declared = false;
    for partial in partials {
        if strut_has_margin(partial) {
            any_strut_declared = true;
            accumulate_ewmh_strut_partial(monitor, root_size, partial, &mut struts);
        }
    }
    for legacy in legacies {
        if strut_has_margin(legacy) {
            any_strut_declared = true;
            accumulate_ewmh_strut(monitor, root_size, legacy, &mut struts);
        }
    }
    if !any_strut_declared && let Some(wa) = workarea {
        return struts_from_workarea(monitor, wa);
    }
    struts
}

fn spans_overlap(a_start: i64, a_end: i64, b_start: i64, b_end: i64) -> bool {
    let (a0, a1) = if a_start <= a_end {
        (a_start, a_end)
    } else {
        (a_end, a_start)
    };
    a0 <= b_end && a1 >= b_start
}

/// Accumulates an EWMH `_NET_WM_STRUT_PARTIAL` property onto `struts` for
/// `monitor` in root X11 pixel coordinates.
///
/// Order: `[left, right, top, bottom, left_start_y, left_end_y, right_start_y,
/// right_end_y, top_start_x, top_end_x, bottom_start_x, bottom_end_x]`.
pub(crate) fn accumulate_ewmh_strut_partial(
    monitor: RectPx,
    root_size: (i32, i32),
    partial: &[i64; 12],
    struts: &mut StrutsPx,
) {
    let root_w = i64::from(root_size.0.max(1));
    let root_h = i64::from(root_size.1.max(1));
    let mon_x = i64::from(monitor.x);
    let mon_y = i64::from(monitor.y);
    let mon_w = i64::from(monitor.width.max(1));
    let mon_h = i64::from(monitor.height.max(1));
    let mon_x_end = mon_x + mon_w - 1;
    let mon_y_end = mon_y + mon_h - 1;
    let half_w = mon_w / 2;
    let half_h = mon_h / 2;

    let [
        left,
        right,
        top,
        bottom,
        left_start_y,
        left_end_y,
        right_start_y,
        right_end_y,
        top_start_x,
        top_end_x,
        bottom_start_x,
        bottom_end_x,
    ] = *partial;

    if left > 0 && spans_overlap(left_start_y, left_end_y, mon_y, mon_y_end) && left > mon_x {
        let eff = (left - mon_x).clamp(0, half_w);
        struts.left = struts.left.max(eff as i32);
    }
    if right > 0
        && spans_overlap(right_start_y, right_end_y, mon_y, mon_y_end)
        && root_w - right < mon_x + mon_w
    {
        let eff = ((mon_x + mon_w) - (root_w - right)).clamp(0, half_w);
        struts.right = struts.right.max(eff as i32);
    }
    if top > 0 && spans_overlap(top_start_x, top_end_x, mon_x, mon_x_end) && top > mon_y {
        let eff = (top - mon_y).clamp(0, half_h);
        struts.top = struts.top.max(eff as i32);
    }
    if bottom > 0
        && spans_overlap(bottom_start_x, bottom_end_x, mon_x, mon_x_end)
        && root_h - bottom < mon_y + mon_h
    {
        let eff = ((mon_y + mon_h) - (root_h - bottom)).clamp(0, half_h);
        struts.bottom = struts.bottom.max(eff as i32);
    }
}

/// Accumulates a legacy EWMH `_NET_WM_STRUT` property `[left, right, top, bottom]`.
pub(crate) fn accumulate_ewmh_strut(
    monitor: RectPx,
    root_size: (i32, i32),
    strut: &[i64; 4],
    struts: &mut StrutsPx,
) {
    let max_x = i64::from(root_size.0.max(1) - 1);
    let max_y = i64::from(root_size.1.max(1) - 1);
    let partial = [
        strut[0], strut[1], strut[2], strut[3], 0, max_y, 0, max_y, 0, max_x, 0, max_x,
    ];
    accumulate_ewmh_strut_partial(monitor, root_size, &partial, struts);
}

/// Fallback strut calculation from intersecting `monitor` with `_NET_WORKAREA`.
pub(crate) fn struts_from_workarea(monitor: RectPx, workarea: RectPx) -> StrutsPx {
    let ix0 = monitor.x.max(workarea.x);
    let iy0 = monitor.y.max(workarea.y);
    let ix1 = (monitor.x + monitor.width).min(workarea.x + workarea.width);
    let iy1 = (monitor.y + monitor.height).min(workarea.y + workarea.height);
    if ix1 <= ix0 || iy1 <= iy0 {
        return StrutsPx::default();
    }
    let half_w = (monitor.width / 2).max(0);
    let half_h = (monitor.height / 2).max(0);
    StrutsPx {
        left: (ix0 - monitor.x).clamp(0, half_w),
        right: ((monitor.x + monitor.width) - ix1).clamp(0, half_w),
        top: (iy0 - monitor.y).clamp(0, half_h),
        bottom: ((monitor.y + monitor.height) - iy1).clamp(0, half_h),
    }
}

/// Converts a monitor's pixel geometry minus `struts` into logical points.
pub(crate) fn visible_bounds_from_struts(
    monitor: RectPx,
    struts: StrutsPx,
    scale: f32,
) -> Bounds<Points> {
    let scale = scale.max(1.0);
    let s_left = struts.left.max(0);
    let s_right = struts.right.max(0);
    let s_top = struts.top.max(0);
    let s_bottom = struts.bottom.max(0);
    let x = monitor.x + s_left;
    let y = monitor.y + s_top;
    let w = (monitor.width - s_left - s_right).max(1);
    let h = (monitor.height - s_top - s_bottom).max(1);
    Bounds::new(
        point(Points(x as f32 / scale), Points(y as f32 / scale)),
        size(Points(w as f32 / scale), Points(h as f32 / scale)),
    )
}

/// Synthesizes a tray icon frame in logical points from a StatusNotifierItem
/// `Activate(x, y)` coordinate (or pointer position) and the enclosing
/// monitor's EWMH panel struts.
///
/// Matches macOS status item and Windows notification area frames so apps can
/// place `WindowKind::Popup` windows beside the icon with the same logic.
pub(crate) fn tray_bounds_from_click(
    monitor: RectPx,
    struts: StrutsPx,
    click_px: (i32, i32),
    scale: f32,
) -> Bounds<Points> {
    let scale = scale.max(1.0);
    let (cx, cy) = click_px;
    let min_x = monitor.x;
    let min_y = monitor.y;
    let max_x = monitor.x + monitor.width.max(1);
    let max_y = monitor.y + monitor.height.max(1);

    let (x, y, w, h) = if struts.top > 0 && cy <= min_y + struts.top + PANEL_EDGE_TOLERANCE_PX {
        let w = struts
            .top
            .clamp(MIN_TRAY_ICON_SIDE_PX, MAX_TRAY_ICON_SIDE_PX)
            .min(monitor.width.max(1));
        let x = (cx - w / 2).clamp(min_x, (max_x - w).max(min_x));
        (x, min_y, w, struts.top)
    } else if struts.bottom > 0 && cy >= max_y - struts.bottom - PANEL_EDGE_TOLERANCE_PX {
        let w = struts
            .bottom
            .clamp(MIN_TRAY_ICON_SIDE_PX, MAX_TRAY_ICON_SIDE_PX)
            .min(monitor.width.max(1));
        let x = (cx - w / 2).clamp(min_x, (max_x - w).max(min_x));
        (x, max_y - struts.bottom, w, struts.bottom)
    } else if struts.left > 0 && cx <= min_x + struts.left + PANEL_EDGE_TOLERANCE_PX {
        let h = struts
            .left
            .clamp(MIN_TRAY_ICON_SIDE_PX, MAX_TRAY_ICON_SIDE_PX)
            .min(monitor.height.max(1));
        let y = (cy - h / 2).clamp(min_y, (max_y - h).max(min_y));
        (min_x, y, struts.left, h)
    } else if struts.right > 0 && cx >= max_x - struts.right - PANEL_EDGE_TOLERANCE_PX {
        let h = struts
            .right
            .clamp(MIN_TRAY_ICON_SIDE_PX, MAX_TRAY_ICON_SIDE_PX)
            .min(monitor.height.max(1));
        let y = (cy - h / 2).clamp(min_y, (max_y - h).max(min_y));
        (max_x - struts.right, y, struts.right, h)
    } else {
        let side = (FALLBACK_TRAY_ICON_SIDE_PT * scale).round().max(1.0) as i32;
        let w = side.min(monitor.width.max(1));
        let h = side.min(monitor.height.max(1));
        let x = (cx - w / 2).clamp(min_x, (max_x - w).max(min_x));
        let y = (cy - h / 2).clamp(min_y, (max_y - h).max(min_y));
        (x, y, w, h)
    };

    Bounds::new(
        point(Points(x as f32 / scale), Points(y as f32 / scale)),
        size(Points(w as f32 / scale), Points(h as f32 / scale)),
    )
}

fn distance_sq_to_rect(r: RectPx, px: i32, py: i32) -> i64 {
    let cx = i64::from(px.clamp(r.x, r.x + r.width.max(1) - 1));
    let cy = i64::from(py.clamp(r.y, r.y + r.height.max(1) - 1));
    let dx = i64::from(px) - cx;
    let dy = i64::from(py) - cy;
    dx * dx + dy * dy
}

fn monitor_rect_px(monitor: &gdk::Monitor) -> (RectPx, f32) {
    let g = monitor.geometry();
    let scale = monitor.scale_factor().max(1);
    let rect = RectPx {
        x: g.x() * scale,
        y: g.y() * scale,
        width: g.width() * scale,
        height: g.height() * scale,
    };
    let logical_scale = (monitor.scale() as f32).max(1.0);
    (rect, logical_scale)
}

fn window_scale(window: &gtk::Window) -> f32 {
    window
        .surface()
        .map_or(window.scale_factor() as f64, |s| s.scale())
        .max(1.0) as f32
}

#[repr(C)]
struct XSizeHints {
    flags: c_long,
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
    min_width: c_int,
    min_height: c_int,
    max_width: c_int,
    max_height: c_int,
    width_inc: c_int,
    height_inc: c_int,
    min_aspect_x: c_int,
    min_aspect_y: c_int,
    max_aspect_x: c_int,
    max_aspect_y: c_int,
    base_width: c_int,
    base_height: c_int,
    win_gravity: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct XReparentEvent {
    type_: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    event: XWindow,
    window: XWindow,
    parent: XWindow,
    x: c_int,
    y: c_int,
    override_redirect: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct XConfigureEvent {
    type_: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    event: XWindow,
    window: XWindow,
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
    border_width: c_int,
    above: XWindow,
    override_redirect: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct XPropertyEvent {
    type_: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: XWindow,
    atom: Atom,
    time: c_ulong,
    state: c_int,
}

#[repr(C)]
struct XWindowAttributes {
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
    border_width: c_int,
    depth: c_int,
    visual: *mut c_void,
    root: XWindow,
    class: c_int,
    bit_gravity: c_int,
    win_gravity: c_int,
    backing_store: c_int,
    backing_planes: c_ulong,
    backing_pixel: c_ulong,
    save_under: c_int,
    colormap: c_ulong,
    map_installed: c_int,
    map_state: c_int,
    all_event_masks: c_long,
    your_event_mask: c_long,
    do_not_propagate_mask: c_long,
    override_redirect: c_int,
    screen: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct XClientMessageEvent {
    type_: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: XWindow,
    message_type: Atom,
    format: c_int,
    data: [c_long; 5],
}

#[repr(C)]
union XEvent {
    type_: c_int,
    reparent: XReparentEvent,
    configure: XConfigureEvent,
    property: XPropertyEvent,
    client: XClientMessageEvent,
    pad: [c_long; 24],
}

#[link(name = "dl")]
unsafe extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

/// A symbol from `lib` (or the process itself when `lib` is null).
unsafe fn sym<T: Copy>(lib: *mut c_void, name: &CStr) -> Option<T> {
    // SAFETY: caller names a function matching type `T`.
    unsafe {
        let p = dlsym(lib, name.as_ptr());
        (!p.is_null()).then(|| std::mem::transmute_copy::<*mut c_void, T>(&p))
    }
}

type XQueryPointerFn = unsafe extern "C" fn(
    *mut Display,
    XWindow,
    *mut XWindow,
    *mut XWindow,
    *mut c_int,
    *mut c_int,
    *mut c_int,
    *mut c_int,
    *mut c_uint,
) -> c_int;

type XGetWindowPropertyFn = unsafe extern "C" fn(
    *mut Display,
    XWindow,
    Atom,
    c_long,
    c_long,
    c_int,
    Atom,
    *mut Atom,
    *mut c_int,
    *mut c_ulong,
    *mut c_ulong,
    *mut *mut u8,
) -> c_int;

type XChangePropertyFn = unsafe extern "C" fn(
    *mut Display,
    XWindow,
    Atom,
    Atom,
    c_int,
    c_int,
    *const u8,
    c_int,
) -> c_int;

type XTranslateCoordinatesFn = unsafe extern "C" fn(
    *mut Display,
    XWindow,
    XWindow,
    c_int,
    c_int,
    *mut c_int,
    *mut c_int,
    *mut XWindow,
) -> c_int;

/// Xlib and GDK X11 entry points resolved once on the GTK main thread.
struct X11 {
    dpy: *mut Display,
    gdk_display: *mut c_void,
    root: XWindow,
    error_trap_push: unsafe extern "C" fn(*mut c_void),
    error_trap_pop_ignored: unsafe extern "C" fn(*mut c_void),
    surface_xid: unsafe extern "C" fn(*mut c_void) -> XWindow,
    set_skip_taskbar: unsafe extern "C" fn(*mut c_void, c_int),
    set_skip_pager: unsafe extern "C" fn(*mut c_void, c_int),
    move_to_current_desktop: unsafe extern "C" fn(*mut c_void),
    default_screen: unsafe extern "C" fn(*mut Display) -> c_int,
    display_width: unsafe extern "C" fn(*mut Display, c_int) -> c_int,
    display_height: unsafe extern "C" fn(*mut Display, c_int) -> c_int,
    query_pointer: XQueryPointerFn,
    get_window_attributes:
        unsafe extern "C" fn(*mut Display, XWindow, *mut XWindowAttributes) -> c_int,
    select_input: unsafe extern "C" fn(*mut Display, XWindow, c_long) -> c_int,
    get_window_property: XGetWindowPropertyFn,
    change_property: XChangePropertyFn,
    xfree: unsafe extern "C" fn(*mut c_void) -> c_int,
    translate_coordinates: XTranslateCoordinatesFn,
    alloc_size_hints: unsafe extern "C" fn() -> *mut XSizeHints,
    get_wm_normal_hints:
        unsafe extern "C" fn(*mut Display, XWindow, *mut XSizeHints, *mut c_long) -> c_int,
    set_wm_normal_hints: unsafe extern "C" fn(*mut Display, XWindow, *mut XSizeHints),
    move_window: unsafe extern "C" fn(*mut Display, XWindow, c_int, c_int) -> c_int,
    send_event: unsafe extern "C" fn(*mut Display, XWindow, c_int, c_long, *mut XEvent) -> c_int,
    flush: unsafe extern "C" fn(*mut Display) -> c_int,
    atom_net_supported: Atom,
    atom_net_client_list: Atom,
    atom_net_wm_strut_partial: Atom,
    atom_net_wm_strut: Atom,
    atom_net_workarea: Atom,
    atom_net_frame_extents: Atom,
    atom_gtk_frame_extents: Atom,
    atom_net_wm_state: Atom,
    atom_net_wm_state_above: Atom,
    atom_net_wm_state_below: Atom,
    atom_net_wm_state_skip_taskbar: Atom,
    atom_net_wm_state_skip_pager: Atom,
    atom_net_wm_state_sticky: Atom,
    atom_net_moveresize_window: Atom,
}

struct WatchedWindow {
    xid: XWindow,
    surface_key: u64,
    surface: Weak<Surface>,
    id: NodeId,
    pending: bool,
}

#[derive(Default)]
struct XEventState {
    installed: bool,
    root_selected: bool,
    windows: Vec<WatchedWindow>,
    workarea_watchers: Vec<Weak<Surface>>,
    workarea_pending: bool,
    flush_scheduled: bool,
}

thread_local! {
    static X11_API: OnceCell<Option<X11>> = const { OnceCell::new() };
    static XEVENT_STATE: RefCell<XEventState> = RefCell::new(XEventState::default());
}

impl X11 {
    fn with<R>(f: impl FnOnce(&X11) -> R) -> Option<R> {
        X11_API
            .try_with(|cell| cell.get_or_init(Self::load).as_ref().map(f))
            .ok()
            .flatten()
    }

    fn load() -> Option<Self> {
        let display = gdk::Display::default()?;
        if display.type_().name() != "GdkX11Display" {
            return None;
        }
        // SAFETY: plain `dlopen`; the library stays loaded for the process.
        let lib = unsafe { dlopen(c"libX11.so.6".as_ptr(), RTLD_NOW) };
        if lib.is_null() {
            return None;
        }
        // SAFETY: signatures match Xlib and GDK 4 X11 headers.
        unsafe {
            let get_xdisplay: unsafe extern "C" fn(*mut c_void) -> *mut Display =
                sym(std::ptr::null_mut(), c"gdk_x11_display_get_xdisplay")?;
            let gdk_display = display.as_ptr().cast::<c_void>();
            let dpy = get_xdisplay(gdk_display);
            if dpy.is_null() {
                return None;
            }
            let default_root: unsafe extern "C" fn(*mut Display) -> XWindow =
                sym(lib, c"XDefaultRootWindow")?;
            let intern_atom: unsafe extern "C" fn(*mut Display, *const c_char, c_int) -> Atom =
                sym(lib, c"XInternAtom")?;
            let root = default_root(dpy);
            Some(Self {
                dpy,
                gdk_display,
                root,
                error_trap_push: sym(std::ptr::null_mut(), c"gdk_x11_display_error_trap_push")?,
                error_trap_pop_ignored: sym(
                    std::ptr::null_mut(),
                    c"gdk_x11_display_error_trap_pop_ignored",
                )?,
                surface_xid: sym(std::ptr::null_mut(), c"gdk_x11_surface_get_xid")?,
                set_skip_taskbar: sym(
                    std::ptr::null_mut(),
                    c"gdk_x11_surface_set_skip_taskbar_hint",
                )?,
                set_skip_pager: sym(std::ptr::null_mut(), c"gdk_x11_surface_set_skip_pager_hint")?,
                move_to_current_desktop: sym(
                    std::ptr::null_mut(),
                    c"gdk_x11_surface_move_to_current_desktop",
                )?,
                default_screen: sym(lib, c"XDefaultScreen")?,
                display_width: sym(lib, c"XDisplayWidth")?,
                display_height: sym(lib, c"XDisplayHeight")?,
                query_pointer: sym(lib, c"XQueryPointer")?,
                get_window_attributes: sym(lib, c"XGetWindowAttributes")?,
                select_input: sym(lib, c"XSelectInput")?,
                get_window_property: sym(lib, c"XGetWindowProperty")?,
                change_property: sym(lib, c"XChangeProperty")?,
                xfree: sym(lib, c"XFree")?,
                translate_coordinates: sym(lib, c"XTranslateCoordinates")?,
                alloc_size_hints: sym(lib, c"XAllocSizeHints")?,
                get_wm_normal_hints: sym(lib, c"XGetWMNormalHints")?,
                set_wm_normal_hints: sym(lib, c"XSetWMNormalHints")?,
                move_window: sym(lib, c"XMoveWindow")?,
                send_event: sym(lib, c"XSendEvent")?,
                flush: sym(lib, c"XFlush")?,
                atom_net_supported: intern_atom(dpy, c"_NET_SUPPORTED".as_ptr(), 0),
                atom_net_client_list: intern_atom(dpy, c"_NET_CLIENT_LIST".as_ptr(), 0),
                atom_net_wm_strut_partial: intern_atom(dpy, c"_NET_WM_STRUT_PARTIAL".as_ptr(), 0),
                atom_net_wm_strut: intern_atom(dpy, c"_NET_WM_STRUT".as_ptr(), 0),
                atom_net_workarea: intern_atom(dpy, c"_NET_WORKAREA".as_ptr(), 0),
                atom_net_frame_extents: intern_atom(dpy, c"_NET_FRAME_EXTENTS".as_ptr(), 0),
                atom_gtk_frame_extents: intern_atom(dpy, c"_GTK_FRAME_EXTENTS".as_ptr(), 0),
                atom_net_wm_state: intern_atom(dpy, c"_NET_WM_STATE".as_ptr(), 0),
                atom_net_wm_state_above: intern_atom(dpy, c"_NET_WM_STATE_ABOVE".as_ptr(), 0),
                atom_net_wm_state_below: intern_atom(dpy, c"_NET_WM_STATE_BELOW".as_ptr(), 0),
                atom_net_wm_state_skip_taskbar: intern_atom(
                    dpy,
                    c"_NET_WM_STATE_SKIP_TASKBAR".as_ptr(),
                    0,
                ),
                atom_net_wm_state_skip_pager: intern_atom(
                    dpy,
                    c"_NET_WM_STATE_SKIP_PAGER".as_ptr(),
                    0,
                ),
                atom_net_wm_state_sticky: intern_atom(dpy, c"_NET_WM_STATE_STICKY".as_ptr(), 0),
                atom_net_moveresize_window: intern_atom(dpy, c"_NET_MOVERESIZE_WINDOW".as_ptr(), 0),
            })
        }
    }

    fn with_error_trap<R>(&self, f: impl FnOnce() -> R) -> R {
        // SAFETY: paired push/pop on the same GDK X11 display on the main thread.
        unsafe {
            (self.error_trap_push)(self.gdk_display);
        }
        let out = f();
        unsafe {
            (self.error_trap_pop_ignored)(self.gdk_display);
        }
        out
    }

    fn root_size(&self) -> (i32, i32) {
        // SAFETY: valid display returned by GDK.
        unsafe {
            let screen = (self.default_screen)(self.dpy);
            let w = (self.display_width)(self.dpy, screen).max(1);
            let h = (self.display_height)(self.dpy, screen).max(1);
            (w, h)
        }
    }

    fn pointer_root_pos(&self) -> Option<(i32, i32)> {
        self.with_error_trap(|| {
            let mut root_ret: XWindow = 0;
            let mut child_ret: XWindow = 0;
            let mut root_x: c_int = 0;
            let mut root_y: c_int = 0;
            let mut win_x: c_int = 0;
            let mut win_y: c_int = 0;
            let mut mask: c_uint = 0;
            // SAFETY: all out pointers are valid stack locals.
            let ok = unsafe {
                (self.query_pointer)(
                    self.dpy,
                    self.root,
                    &mut root_ret,
                    &mut child_ret,
                    &mut root_x,
                    &mut root_y,
                    &mut win_x,
                    &mut win_y,
                    &mut mask,
                )
            };
            (ok != 0).then_some((root_x, root_y))
        })
    }

    fn read_format32_prop(
        &self,
        win: XWindow,
        prop: Atom,
        req_type: Atom,
        max_longs: c_long,
    ) -> Vec<c_ulong> {
        let mut actual_type: Atom = 0;
        let mut actual_format: c_int = 0;
        let mut nitems: c_ulong = 0;
        let mut bytes_after: c_ulong = 0;
        let mut data: *mut u8 = std::ptr::null_mut();
        // SAFETY: Xlib allocates `data` using Xmalloc and expects `XFree`; format-32
        // values are stored as `c_ulong` elements on 64-bit Linux.
        unsafe {
            let status = (self.get_window_property)(
                self.dpy,
                win,
                prop,
                0,
                max_longs,
                0,
                req_type,
                &mut actual_type,
                &mut actual_format,
                &mut nitems,
                &mut bytes_after,
                &mut data,
            );
            if status != 0 || data.is_null() {
                return Vec::new();
            }
            let out = if actual_format == 32 && nitems > 0 {
                std::slice::from_raw_parts(data.cast::<c_ulong>(), nitems as usize).to_vec()
            } else {
                Vec::new()
            };
            (self.xfree)(data.cast::<c_void>());
            out
        }
    }

    fn read_extents(&self, xid: XWindow, atom: Atom) -> FrameExtentsPx {
        let vals = self.read_format32_prop(xid, atom, XA_CARDINAL, 4);
        if vals.len() < 4 {
            return FrameExtentsPx::default();
        }
        let px = |v: c_ulong| v.min(i32::MAX as c_ulong) as i32;
        FrameExtentsPx {
            left: px(vals[0]),
            right: px(vals[1]),
            top: px(vals[2]),
            bottom: px(vals[3]),
        }
    }

    fn wm_supports(&self, atom: Atom) -> bool {
        self.read_format32_prop(self.root, self.atom_net_supported, XA_ATOM, 256)
            .contains(&atom)
    }

    fn panel_struts_for_monitor(&self, monitor: RectPx, root_size: (i32, i32)) -> StrutsPx {
        self.with_error_trap(|| {
            let clients =
                self.read_format32_prop(self.root, self.atom_net_client_list, XA_WINDOW, 1024);
            let mut partials = Vec::new();
            let mut legacies = Vec::new();
            let mut any_strut_declared = false;
            for client in clients {
                let partial = self.read_format32_prop(
                    client,
                    self.atom_net_wm_strut_partial,
                    XA_CARDINAL,
                    12,
                );
                if partial.len() >= 12 {
                    let mut arr = [0i64; 12];
                    for (dst, src) in arr.iter_mut().zip(partial.iter().take(12)) {
                        *dst = *src as i64;
                    }
                    any_strut_declared |= strut_has_margin(&arr);
                    partials.push(arr);
                    continue;
                }
                let legacy =
                    self.read_format32_prop(client, self.atom_net_wm_strut, XA_CARDINAL, 4);
                if legacy.len() >= 4 {
                    let mut arr = [0i64; 4];
                    for (dst, src) in arr.iter_mut().zip(legacy.iter().take(4)) {
                        *dst = *src as i64;
                    }
                    any_strut_declared |= strut_has_margin(&arr);
                    legacies.push(arr);
                }
            }
            let workarea = (!any_strut_declared)
                .then(|| self.read_format32_prop(self.root, self.atom_net_workarea, XA_CARDINAL, 4))
                .filter(|wa| wa.len() >= 4)
                .map(|wa| RectPx {
                    x: wa[0] as i32,
                    y: wa[1] as i32,
                    width: wa[2] as i32,
                    height: wa[3] as i32,
                });
            resolve_monitor_struts(monitor, root_size, &partials, &legacies, workarea)
        })
    }

    fn send_client_message(&self, xid: XWindow, message_type: Atom, data: [c_long; 5]) {
        let mut ev = XEvent { pad: [0; 24] };
        ev.client = XClientMessageEvent {
            type_: CLIENT_MESSAGE,
            serial: 0,
            send_event: 1,
            display: self.dpy,
            window: xid,
            message_type,
            format: 32,
            data,
        };
        // SAFETY: `ev` is a fully initialized `XEvent` union matching Xlib's layout.
        unsafe {
            (self.send_event)(
                self.dpy,
                self.root,
                0,
                SUBSTRUCTURE_REDIRECT_MASK | SUBSTRUCTURE_NOTIFY_MASK,
                &mut ev,
            );
        }
    }

    fn set_wm_state_atom(&self, xid: XWindow, atom: Atom, enabled: bool, is_mapped: bool) {
        if is_mapped {
            let action = if enabled {
                NET_WM_STATE_ADD
            } else {
                NET_WM_STATE_REMOVE
            };
            self.send_client_message(
                xid,
                self.atom_net_wm_state,
                [action, atom as c_long, 0, 0, 0],
            );
        } else {
            let mut states = self.read_format32_prop(xid, self.atom_net_wm_state, XA_ATOM, 64);
            let exists = states.contains(&atom);
            if enabled && !exists {
                states.push(atom);
            } else if !enabled && exists {
                states.retain(|&a| a != atom);
            } else {
                return;
            }
            // SAFETY: format-32 `XA_ATOM` properties take `c_ulong` elements.
            unsafe {
                (self.change_property)(
                    self.dpy,
                    xid,
                    self.atom_net_wm_state,
                    XA_ATOM,
                    32,
                    PROP_MODE_REPLACE,
                    states.as_ptr().cast::<u8>(),
                    states.len() as c_int,
                );
            }
        }
    }
}

/// The usable area of `monitor` after subtracting EWMH panel struts, in logical
/// points. Returns `None` outside X11.
pub(crate) fn visible_bounds(monitor: &gdk::Monitor) -> Option<Bounds<Points>> {
    X11::with(|x11| {
        let (rect, scale) = monitor_rect_px(monitor);
        let root_size = x11.root_size();
        let struts = x11.panel_struts_for_monitor(rect, root_size);
        visible_bounds_from_struts(rect, struts, scale)
    })
}

/// Estimates the tray icon's bounds on X11 from a StatusNotifierItem
/// `Activate(x, y)` click (falling back to `XQueryPointer` when a panel sends
/// `(0, 0)`). Returns `None` outside X11.
pub(crate) fn tray_click_bounds(activate_xy: Option<(i32, i32)>) -> Option<Bounds<Points>> {
    X11::with(|x11| {
        let click_px = activate_xy
            .filter(|&(x, y)| x > 0 || y > 0)
            .or_else(|| x11.pointer_root_pos())?;
        let display = gdk::Display::default()?;
        let monitors = display.monitors();
        let rects: Vec<(RectPx, f32)> = (0..monitors.n_items())
            .filter_map(|i| monitors.item(i).and_downcast::<gdk::Monitor>())
            .map(|m| monitor_rect_px(&m))
            .collect();
        let (rect, scale) = rects
            .iter()
            .copied()
            .find(|(r, _)| r.contains(click_px.0, click_px.1))
            .or_else(|| {
                rects
                    .iter()
                    .copied()
                    .min_by_key(|(r, _)| distance_sq_to_rect(*r, click_px.0, click_px.1))
            })
            .unwrap_or_else(|| {
                let (w, h) = x11.root_size();
                (
                    RectPx {
                        x: 0,
                        y: 0,
                        width: w,
                        height: h,
                    },
                    1.0,
                )
            });
        let struts = x11.panel_struts_for_monitor(rect, x11.root_size());
        Some(tray_bounds_from_click(rect, struts, click_px, scale))
    })
    .flatten()
}

fn ensure_xevent_hook() {
    let already = XEVENT_STATE.with_borrow(|s| s.installed);
    if already {
        return;
    }
    let Some(display) = gdk::Display::default() else {
        return;
    };
    if display.type_().name() != "GdkX11Display" {
        return;
    }
    XEVENT_STATE.with_borrow_mut(|s| s.installed = true);
    display.connect_local("xevent", false, |values| {
        if let Some(Ok(ptr)) = values.get(1).map(|v| v.get::<glib::ffi::gpointer>())
            && !ptr.is_null()
        {
            // SAFETY: `GdkX11Display::xevent` passes a borrowed `*mut XEvent` valid for the signal call.
            let ev = unsafe { &*ptr.cast::<XEvent>() };
            handle_xevent(ev);
        }
        Some(false.to_value())
    });
}

fn handle_xevent(ev: &XEvent) {
    // SAFETY: `type_` is the leading `c_int` of every XEvent variant.
    let kind = unsafe { ev.type_ };
    if kind != REPARENT_NOTIFY && kind != CONFIGURE_NOTIFY && kind != PROPERTY_NOTIFY {
        return;
    }
    let Some((root, atom_workarea, atom_client_list, atom_net_extents, atom_gtk_extents)) =
        X11::with(|x11| {
            (
                x11.root,
                x11.atom_net_workarea,
                x11.atom_net_client_list,
                x11.atom_net_frame_extents,
                x11.atom_gtk_frame_extents,
            )
        })
    else {
        return;
    };
    let _ = XEVENT_STATE.try_with(|cell| {
        let Ok(mut state) = cell.try_borrow_mut() else {
            return;
        };
        let mut dirty = false;
        match kind {
            REPARENT_NOTIFY => {
                // SAFETY: checked `kind == REPARENT_NOTIFY`.
                let xid = unsafe { ev.reparent.window };
                for w in &mut state.windows {
                    if w.xid == xid {
                        w.pending = true;
                        dirty = true;
                    }
                }
            }
            CONFIGURE_NOTIFY => {
                // SAFETY: checked `kind == CONFIGURE_NOTIFY`.
                let xid = unsafe { ev.configure.window };
                for w in &mut state.windows {
                    if w.xid == xid {
                        w.pending = true;
                        dirty = true;
                    }
                }
            }
            PROPERTY_NOTIFY => {
                // SAFETY: checked `kind == PROPERTY_NOTIFY`.
                let prop = unsafe { ev.property };
                if prop.window == root
                    && (prop.atom == atom_workarea || prop.atom == atom_client_list)
                {
                    if !state.workarea_watchers.is_empty() {
                        state.workarea_pending = true;
                        dirty = true;
                    }
                } else if prop.atom == atom_net_extents || prop.atom == atom_gtk_extents {
                    for w in &mut state.windows {
                        if w.xid == prop.window {
                            w.pending = true;
                            dirty = true;
                        }
                    }
                }
            }
            _ => {}
        }
        if dirty && !state.flush_scheduled {
            state.flush_scheduled = true;
            glib::idle_add_local_once(flush_pending_xevents);
        }
    });
}

fn flush_pending_xevents() {
    let (pending_windows, workarea_surfaces) = XEVENT_STATE.with_borrow_mut(|state| {
        state.flush_scheduled = false;
        state.windows.retain(|w| w.surface.strong_count() > 0);
        state.workarea_watchers.retain(|w| w.strong_count() > 0);
        let mut pending_windows = Vec::new();
        for w in &mut state.windows {
            if w.pending {
                w.pending = false;
                if let Some(surface) = w.surface.upgrade() {
                    pending_windows.push((surface, w.id));
                }
            }
        }
        let workarea_surfaces = if state.workarea_pending {
            state.workarea_pending = false;
            state
                .workarea_watchers
                .iter()
                .filter_map(Weak::upgrade)
                .collect()
        } else {
            Vec::new()
        };
        (pending_windows, workarea_surfaces)
    });
    for (surface, id) in pending_windows {
        crate::window::x11_geometry_changed(&surface, id);
    }
    if !workarea_surfaces.is_empty() {
        let list = crate::window::displays();
        for surface in workarea_surfaces {
            crate::window::workarea_changed(&surface, &list);
        }
    }
}

/// Watches `window`'s X11 geometry and frame/shadow extent changes so moves
/// and external repositions report through [`crate::window::x11_geometry_changed`].
/// No-op outside X11 or before realization.
pub(crate) fn watch_window(window: &gtk::Window, surface: &Rc<Surface>, id: NodeId) {
    let Some(gdk_surface) = window.surface() else {
        return;
    };
    let Some(xid) = X11::with(|x11| {
        // SAFETY: valid realized GDK X11 surface.
        unsafe { (x11.surface_xid)(gdk_surface.as_ptr().cast::<c_void>()) }
    }) else {
        return;
    };
    if xid == 0 {
        return;
    }
    ensure_xevent_hook();
    let surface_key = surface.key();
    XEVENT_STATE.with_borrow_mut(|state| {
        state.windows.retain(|w| w.surface.strong_count() > 0);
        if let Some(entry) = state
            .windows
            .iter_mut()
            .find(|w| w.surface_key == surface_key && w.id == id)
        {
            entry.xid = xid;
            entry.surface = Rc::downgrade(surface);
            entry.pending = false;
        } else {
            state.windows.push(WatchedWindow {
                xid,
                surface_key,
                surface: Rc::downgrade(surface),
                id,
                pending: false,
            });
        }
    });
}

/// Stops watching window `(surface, id)` for X11 geometry changes.
pub(crate) fn unwatch_window(surface: &Surface, id: NodeId) {
    let surface_key = surface.key();
    let _ = XEVENT_STATE.try_with(|state| {
        state.borrow_mut().windows.retain(|w| {
            w.surface.strong_count() > 0 && !(w.surface_key == surface_key && w.id == id)
        });
    });
}

/// Watches root `_NET_WORKAREA` and `_NET_CLIENT_LIST` changes on X11 so
/// `displays()` tracks panels added, resized, or removed at runtime.
/// No-op outside X11.
pub(crate) fn watch_workarea(surface: &Rc<Surface>) {
    let selected = X11::with(|x11| {
        ensure_xevent_hook();
        let need_select = XEVENT_STATE.with_borrow(|s| !s.root_selected);
        if need_select {
            let ok = x11.with_error_trap(|| {
                let mut attrs: XWindowAttributes = unsafe { std::mem::zeroed() };
                // SAFETY: valid display and root window; preserves GDK's event mask.
                let status = unsafe { (x11.get_window_attributes)(x11.dpy, x11.root, &mut attrs) };
                if status == 0 {
                    return false;
                }
                unsafe {
                    (x11.select_input)(
                        x11.dpy,
                        x11.root,
                        attrs.your_event_mask | PROPERTY_CHANGE_MASK,
                    );
                    (x11.flush)(x11.dpy);
                }
                true
            });
            if ok {
                XEVENT_STATE.with_borrow_mut(|s| s.root_selected = true);
            }
        }
        true
    });
    if selected.is_none() {
        return;
    }
    let key = surface.key();
    XEVENT_STATE.with_borrow_mut(|state| {
        state.workarea_watchers.retain(|w| w.strong_count() > 0);
        if !state
            .workarea_watchers
            .iter()
            .any(|w| w.upgrade().is_some_and(|s| s.key() == key))
        {
            state.workarea_watchers.push(Rc::downgrade(surface));
        }
    });
}

/// Whether windows show on X11, where they have places.
pub(crate) fn active() -> bool {
    X11::with(|_| ()).is_some()
}

/// The visible outer top-left corner of `window` in screen points on X11,
/// compensating for `_NET_FRAME_EXTENTS` and `_GTK_FRAME_EXTENTS`.
/// Returns `None` outside X11 or before the window is realized.
pub(crate) fn window_origin(window: &gtk::Window) -> Option<Point<Points>> {
    window_origins(window).map(|(outer, _)| outer)
}

/// [`window_origin`], and where the window's own content starts: below the
/// title bar and inside the borders the window manager draws, if any.
pub(crate) fn window_origins(window: &gtk::Window) -> Option<(Point<Points>, Point<Points>)> {
    let surface = window.surface()?;
    let scale = window_scale(window);
    X11::with(|x11| {
        x11.with_error_trap(|| {
            // SAFETY: valid realized GDK X11 surface.
            let xid = unsafe { (x11.surface_xid)(surface.as_ptr().cast::<c_void>()) };
            if xid == 0 {
                return None;
            }
            let mut dest_x: c_int = 0;
            let mut dest_y: c_int = 0;
            let mut child: XWindow = 0;
            let ok = unsafe {
                (x11.translate_coordinates)(
                    x11.dpy,
                    xid,
                    x11.root,
                    0,
                    0,
                    &mut dest_x,
                    &mut dest_y,
                    &mut child,
                )
            };
            if ok == 0 {
                return None;
            }
            let net = x11.read_extents(xid, x11.atom_net_frame_extents);
            let gtk = x11.read_extents(xid, x11.atom_gtk_frame_extents);
            let at = |net| visible_origin_from_client((dest_x, dest_y), net, gtk, scale);
            Some((at(net), at(FrameExtentsPx::default())))
        })
    })
    .flatten()
}

/// What the window manager's frame adds to `window`'s size, in logical points.
pub(crate) fn frame_margins(window: &gtk::Window) -> Option<Size<Points>> {
    let surface = window.surface()?;
    let scale = window_scale(window);
    X11::with(|x11| {
        x11.with_error_trap(|| {
            // SAFETY: valid realized GDK X11 surface.
            let xid = unsafe { (x11.surface_xid)(surface.as_ptr().cast::<c_void>()) };
            if xid == 0 {
                return None;
            }
            let net = x11.read_extents(xid, x11.atom_net_frame_extents);
            Some(size(
                Points((net.left + net.right) as f32 / scale),
                Points((net.top + net.bottom) as f32 / scale),
            ))
        })
    })
    .flatten()
}

/// Moves `window`'s visible outer top-left corner to `origin` (screen points)
/// on X11, compensating for `_GTK_FRAME_EXTENTS`. No-op outside X11 or before
/// the window is realized.
pub(crate) fn move_window(window: &gtk::Window, origin: Point<Points>) {
    let Some(surface) = window.surface() else {
        return;
    };
    let scale = window_scale(window);
    let is_mapped = window.is_mapped();
    X11::with(|x11| {
        x11.with_error_trap(|| {
            // SAFETY: valid realized GDK X11 surface.
            let xid = unsafe { (x11.surface_xid)(surface.as_ptr().cast::<c_void>()) };
            if xid == 0 {
                return;
            }
            let gtk = x11.read_extents(xid, x11.atom_gtk_frame_extents);
            let (x, y) = move_target_from_visible(origin, gtk, scale);
            // SAFETY: `XAllocSizeHints` allocates a zeroed `XSizeHints`, released with `XFree`.
            unsafe {
                let hints = (x11.alloc_size_hints)();
                if !hints.is_null() {
                    let mut supplied: c_long = 0;
                    let _ = (x11.get_wm_normal_hints)(x11.dpy, xid, hints, &mut supplied);
                    (*hints).flags |= US_POSITION | P_POSITION | P_WIN_GRAVITY;
                    (*hints).x = x;
                    (*hints).y = y;
                    (*hints).win_gravity = NORTH_WEST_GRAVITY;
                    (x11.set_wm_normal_hints)(x11.dpy, xid, hints);
                    (x11.xfree)(hints.cast::<c_void>());
                }
            }
            if is_mapped && x11.wm_supports(x11.atom_net_moveresize_window) {
                let flags = c_long::from(NORTH_WEST_GRAVITY) | (1 << 8) | (1 << 9) | (1 << 12);
                x11.send_client_message(
                    xid,
                    x11.atom_net_moveresize_window,
                    [flags, c_long::from(x), c_long::from(y), 0, 0],
                );
            } else {
                // SAFETY: valid X11 display and window id.
                unsafe {
                    (x11.move_window)(x11.dpy, xid, x, y);
                }
            }
            // SAFETY: valid X11 display.
            unsafe {
                (x11.flush)(x11.dpy);
            }
        });
    });
}

/// Moves `window` from a separate X11 connection to simulate an external move
/// (WM drag, `wmctrl`, another client) in tests.
#[cfg(test)]
pub(crate) fn external_move_for_test(window: &gtk::Window, origin: Point<Points>) {
    let Some(surface) = window.surface() else {
        return;
    };
    let scale = window_scale(window);
    X11::with(|x11| {
        let Some((xid, target, use_net, root, net_mr)) = x11.with_error_trap(|| {
            // SAFETY: valid realized GDK X11 surface.
            let xid = unsafe { (x11.surface_xid)(surface.as_ptr().cast::<c_void>()) };
            if xid == 0 {
                return None;
            }
            let gtk = x11.read_extents(xid, x11.atom_gtk_frame_extents);
            let target = move_target_from_visible(origin, gtk, scale);
            let use_net = x11.wm_supports(x11.atom_net_moveresize_window);
            Some((
                xid,
                target,
                use_net,
                x11.root,
                x11.atom_net_moveresize_window,
            ))
        }) else {
            return;
        };
        // SAFETY: plain `dlopen` of libX11 with standard Xlib signatures.
        unsafe {
            let lib = dlopen(c"libX11.so.6".as_ptr(), RTLD_NOW);
            if lib.is_null() {
                return;
            }
            let (Some(open), Some(close), Some(move_win), Some(send_ev), Some(flush)) = (
                sym::<unsafe extern "C" fn(*const c_char) -> *mut Display>(lib, c"XOpenDisplay"),
                sym::<unsafe extern "C" fn(*mut Display) -> c_int>(lib, c"XCloseDisplay"),
                sym::<unsafe extern "C" fn(*mut Display, XWindow, c_int, c_int) -> c_int>(
                    lib,
                    c"XMoveWindow",
                ),
                sym::<
                    unsafe extern "C" fn(
                        *mut Display,
                        XWindow,
                        c_int,
                        c_long,
                        *mut XEvent,
                    ) -> c_int,
                >(lib, c"XSendEvent"),
                sym::<unsafe extern "C" fn(*mut Display) -> c_int>(lib, c"XFlush"),
            ) else {
                return;
            };
            let ext_dpy = open(std::ptr::null());
            if ext_dpy.is_null() {
                return;
            }
            if use_net {
                let flags = c_long::from(NORTH_WEST_GRAVITY) | (1 << 8) | (1 << 9) | (1 << 12);
                let mut ev = XEvent { pad: [0; 24] };
                ev.client = XClientMessageEvent {
                    type_: CLIENT_MESSAGE,
                    serial: 0,
                    send_event: 1,
                    display: ext_dpy,
                    window: xid,
                    message_type: net_mr,
                    format: 32,
                    data: [flags, c_long::from(target.0), c_long::from(target.1), 0, 0],
                };
                send_ev(
                    ext_dpy,
                    root,
                    0,
                    SUBSTRUCTURE_REDIRECT_MASK | SUBSTRUCTURE_NOTIFY_MASK,
                    &mut ev,
                );
            } else {
                move_win(ext_dpy, xid, target.0, target.1);
            }
            flush(ext_dpy);
            close(ext_dpy);
        }
    });
}

/// Publishes a dummy `_NET_WM_STRUT_PARTIAL` panel on a separate X11
/// connection and returns the window's cleanup handle so tests can verify
/// dynamic `_NET_WORKAREA` / `_NET_CLIENT_LIST` updates.
#[cfg(test)]
pub(crate) fn spawn_test_strut_window(top_px: i32) -> Option<TestStrutWindow> {
    X11::with(|x11| {
        let root = x11.root;
        let (root_w, _) = x11.root_size();
        // SAFETY: standard Xlib calls on a temporary display connection.
        unsafe {
            let lib = dlopen(c"libX11.so.6".as_ptr(), RTLD_NOW);
            if lib.is_null() {
                return None;
            }
            let (
                Some(open),
                Some(close),
                Some(create_simple),
                Some(change_prop),
                Some(intern),
                Some(map),
                Some(destroy),
                Some(flush),
                Some(sync),
            ) = (
                sym::<unsafe extern "C" fn(*const c_char) -> *mut Display>(lib, c"XOpenDisplay"),
                sym::<unsafe extern "C" fn(*mut Display) -> c_int>(lib, c"XCloseDisplay"),
                sym::<
                    unsafe extern "C" fn(
                        *mut Display,
                        XWindow,
                        c_int,
                        c_int,
                        c_uint,
                        c_uint,
                        c_uint,
                        c_ulong,
                        c_ulong,
                    ) -> XWindow,
                >(lib, c"XCreateSimpleWindow"),
                sym::<XChangePropertyFn>(lib, c"XChangeProperty"),
                sym::<unsafe extern "C" fn(*mut Display, *const c_char, c_int) -> Atom>(
                    lib,
                    c"XInternAtom",
                ),
                sym::<unsafe extern "C" fn(*mut Display, XWindow) -> c_int>(lib, c"XMapWindow"),
                sym::<unsafe extern "C" fn(*mut Display, XWindow) -> c_int>(lib, c"XDestroyWindow"),
                sym::<unsafe extern "C" fn(*mut Display) -> c_int>(lib, c"XFlush"),
                sym::<unsafe extern "C" fn(*mut Display, c_int) -> c_int>(lib, c"XSync"),
            )
            else {
                return None;
            };
            let dpy = open(std::ptr::null());
            if dpy.is_null() {
                return None;
            }
            let win = create_simple(
                dpy,
                root,
                0,
                0,
                root_w.max(1) as c_uint,
                top_px.max(1) as c_uint,
                0,
                0,
                0,
            );
            let atom_type = intern(dpy, c"_NET_WM_WINDOW_TYPE".as_ptr(), 0);
            let atom_dock = intern(dpy, c"_NET_WM_WINDOW_TYPE_DOCK".as_ptr(), 0);
            change_prop(
                dpy,
                win,
                atom_type,
                XA_ATOM,
                32,
                PROP_MODE_REPLACE,
                (&raw const atom_dock).cast::<u8>(),
                1,
            );
            let atom_partial = intern(dpy, c"_NET_WM_STRUT_PARTIAL".as_ptr(), 0);
            let partial: [c_ulong; 12] = [
                0,
                0,
                top_px.max(0) as c_ulong,
                0,
                0,
                0,
                0,
                0,
                0,
                (root_w.max(1) - 1) as c_ulong,
                0,
                0,
            ];
            change_prop(
                dpy,
                win,
                atom_partial,
                XA_CARDINAL,
                32,
                PROP_MODE_REPLACE,
                partial.as_ptr().cast::<u8>(),
                12,
            );
            map(dpy, win);
            flush(dpy);
            sync(dpy, 0);
            Some(TestStrutWindow {
                dpy,
                win,
                destroy,
                flush,
                sync,
                close,
            })
        }
    })
    .flatten()
}

#[cfg(test)]
pub(crate) struct TestStrutWindow {
    dpy: *mut Display,
    win: XWindow,
    destroy: unsafe extern "C" fn(*mut Display, XWindow) -> c_int,
    flush: unsafe extern "C" fn(*mut Display) -> c_int,
    sync: unsafe extern "C" fn(*mut Display, c_int) -> c_int,
    close: unsafe extern "C" fn(*mut Display) -> c_int,
}

#[cfg(test)]
impl Drop for TestStrutWindow {
    fn drop(&mut self) {
        // SAFETY: valid temporary connection and window created in `spawn_test_strut_window`.
        unsafe {
            (self.destroy)(self.dpy, self.win);
            (self.flush)(self.dpy);
            (self.sync)(self.dpy, 0);
            (self.close)(self.dpy);
        }
    }
}

/// Returns whether a WM advertising `_NET_SUPPORTING_WM_CHECK` is running.
#[cfg(test)]
pub(crate) fn has_wm_for_test() -> bool {
    X11::with(|x11| {
        x11.with_error_trap(|| {
            // SAFETY: valid display and `dlopen`ed libX11.
            let check_atom = unsafe {
                let lib = dlopen(c"libX11.so.6".as_ptr(), RTLD_NOW);
                if lib.is_null() {
                    return false;
                }
                let Some(intern) = sym::<
                    unsafe extern "C" fn(*mut Display, *const c_char, c_int) -> Atom,
                >(lib, c"XInternAtom") else {
                    return false;
                };
                intern(x11.dpy, c"_NET_SUPPORTING_WM_CHECK".as_ptr(), 1)
            };
            check_atom != 0
                && !x11
                    .read_format32_prop(x11.root, check_atom, XA_WINDOW, 1)
                    .is_empty()
                && x11.wm_supports(x11.atom_net_moveresize_window)
        })
    })
    .unwrap_or(false)
}

/// Applies window manager hints that GTK 4 does not expose (`taskbar`,
/// `level`, `workspaces`) on X11. No-op outside X11 or before realization.
pub(crate) fn apply_window_hints(window: &gtk::Window, attrs: &WindowAttributes) {
    let Some(surface) = window.surface() else {
        return;
    };
    let surface_ptr = surface.as_ptr().cast::<c_void>();
    let is_mapped = window.is_mapped();
    X11::with(|x11| {
        x11.with_error_trap(|| {
            // SAFETY: valid realized GDK X11 surface.
            let xid = unsafe { (x11.surface_xid)(surface_ptr) };
            if xid == 0 {
                return;
            }
            if let Some(taskbar) = attrs.taskbar {
                let skip = i32::from(!taskbar);
                unsafe {
                    (x11.set_skip_taskbar)(surface_ptr, skip);
                    (x11.set_skip_pager)(surface_ptr, skip);
                }
                x11.set_wm_state_atom(xid, x11.atom_net_wm_state_skip_taskbar, !taskbar, is_mapped);
                x11.set_wm_state_atom(xid, x11.atom_net_wm_state_skip_pager, !taskbar, is_mapped);
            }
            if let Some(level) = attrs.level {
                let (above, below) = match level {
                    WindowLevel::Floating | WindowLevel::AboveDock | WindowLevel::ScreenSaver => {
                        (true, false)
                    }
                    WindowLevel::DesktopIcon => (false, true),
                    _ => (false, false),
                };
                x11.set_wm_state_atom(xid, x11.atom_net_wm_state_above, above, is_mapped);
                x11.set_wm_state_atom(xid, x11.atom_net_wm_state_below, below, is_mapped);
            }
            if let Some(workspaces) = attrs.workspaces {
                let sticky = workspaces == Workspaces::All;
                x11.set_wm_state_atom(xid, x11.atom_net_wm_state_sticky, sticky, is_mapped);
                if !sticky {
                    // SAFETY: valid realized GDK X11 surface.
                    unsafe {
                        (x11.move_to_current_desktop)(surface_ptr);
                    }
                }
            }
            // SAFETY: valid X11 display.
            unsafe {
                (x11.flush)(x11.dpy);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const MON_1080P: RectPx = RectPx {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };

    #[test]
    fn strut_partial_applies_only_to_overlapping_monitor() {
        let mon_left = RectPx {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let mon_right = RectPx {
            x: 1920,
            y: 0,
            width: 2560,
            height: 1440,
        };
        let root_size = (4480, 1440);
        let mut s_left = StrutsPx::default();
        let mut s_right = StrutsPx::default();

        let top_left_panel = [0, 0, 24, 0, 0, 0, 0, 0, 0, 1919, 0, 0];
        accumulate_ewmh_strut_partial(mon_left, root_size, &top_left_panel, &mut s_left);
        accumulate_ewmh_strut_partial(mon_right, root_size, &top_left_panel, &mut s_right);
        assert_eq!(s_left.top, 24);
        assert_eq!(s_right.top, 0);

        let bottom_right_panel = [0, 0, 0, 48, 0, 0, 0, 0, 0, 0, 1920, 4479];
        accumulate_ewmh_strut_partial(mon_left, root_size, &bottom_right_panel, &mut s_left);
        accumulate_ewmh_strut_partial(mon_right, root_size, &bottom_right_panel, &mut s_right);
        assert_eq!(s_left.bottom, 0);
        assert_eq!(s_right.bottom, 48);

        assert_eq!(
            visible_bounds_from_struts(mon_right, s_right, 2.0),
            Bounds::new(
                point(Points(960.0), Points(0.0)),
                size(Points(1280.0), Points(696.0)),
            )
        );
    }

    #[test]
    fn legacy_strut_and_workarea_fallback_compute_margins() {
        let mut s = StrutsPx::default();
        accumulate_ewmh_strut(MON_1080P, (1920, 1080), &[16, 0, 23, 40], &mut s);
        assert_eq!(
            s,
            StrutsPx {
                left: 16,
                right: 0,
                top: 23,
                bottom: 40,
            }
        );

        let wa = RectPx {
            x: 40,
            y: 23,
            width: 1880,
            height: 1017,
        };
        assert_eq!(
            struts_from_workarea(MON_1080P, wa),
            StrutsPx {
                left: 40,
                right: 0,
                top: 23,
                bottom: 40,
            }
        );
    }

    #[test]
    fn tray_bounds_follow_panel_edge_and_hidpi_scale() {
        let top = StrutsPx {
            top: 24,
            ..Default::default()
        };
        assert_eq!(
            tray_bounds_from_click(MON_1080P, top, (1820, 12), 1.0),
            Bounds::new(
                point(Points(1808.0), Points(0.0)),
                size(Points(24.0), Points(24.0)),
            )
        );

        let bottom = StrutsPx {
            bottom: 40,
            ..Default::default()
        };
        assert_eq!(
            tray_bounds_from_click(MON_1080P, bottom, (1850, 1060), 2.0),
            Bounds::new(
                point(Points(915.0), Points(520.0)),
                size(Points(20.0), Points(20.0)),
            )
        );

        let left = StrutsPx {
            left: 36,
            ..Default::default()
        };
        assert_eq!(
            tray_bounds_from_click(MON_1080P, left, (18, 900), 1.0),
            Bounds::new(
                point(Points(0.0), Points(882.0)),
                size(Points(36.0), Points(36.0)),
            )
        );

        let right = StrutsPx {
            right: 48,
            ..Default::default()
        };
        assert_eq!(
            tray_bounds_from_click(MON_1080P, right, (1900, 100), 1.0),
            Bounds::new(
                point(Points(1872.0), Points(76.0)),
                size(Points(48.0), Points(48.0)),
            )
        );

        // Auto-hide panel (no struts): synthetic 24pt square centered on the click.
        assert_eq!(
            tray_bounds_from_click(MON_1080P, StrutsPx::default(), (1910, 4), 1.0),
            Bounds::new(
                point(Points(1896.0), Points(0.0)),
                size(Points(24.0), Points(24.0)),
            )
        );
    }

    #[test]
    fn visible_origin_and_move_target_account_for_ssd_and_csd_extents() {
        let ssd = FrameExtentsPx {
            left: 5,
            right: 5,
            top: 29,
            bottom: 5,
        };
        let none = FrameExtentsPx::default();
        let target = move_target_from_visible(point(Points(200.0), Points(150.0)), none, 1.0);
        assert_eq!(target, (200, 150));
        // Under SSD, moving the frame to (200, 150) puts the client at (205, 179).
        assert_eq!(
            visible_origin_from_client((target.0 + ssd.left, target.1 + ssd.top), ssd, none, 1.0),
            point(Points(200.0), Points(150.0))
        );

        let csd = FrameExtentsPx {
            left: 28,
            right: 28,
            top: 16,
            bottom: 40,
        };
        let target = move_target_from_visible(point(Points(200.0), Points(150.0)), csd, 1.0);
        assert_eq!(target, (172, 134));
        assert_eq!(
            visible_origin_from_client(target, none, csd, 1.0),
            point(Points(200.0), Points(150.0))
        );

        // HiDPI scale 2: extents are already in X11 device pixels.
        let csd_2x = FrameExtentsPx {
            left: 56,
            right: 56,
            top: 32,
            bottom: 80,
        };
        let target_2x = move_target_from_visible(point(Points(200.0), Points(150.0)), csd_2x, 2.0);
        assert_eq!(target_2x, (344, 268));
        assert_eq!(
            visible_origin_from_client(target_2x, none, csd_2x, 2.0),
            point(Points(200.0), Points(150.0))
        );
    }

    #[test]
    fn monitor_without_struts_does_not_fall_back_to_workarea_when_another_monitor_has_a_panel() {
        let mon_left = RectPx {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let mon_right = RectPx {
            x: 1920,
            y: 0,
            width: 2560,
            height: 1440,
        };
        let root_size = (4480, 1440);
        let top_left_panel = [[0, 0, 28, 0, 0, 0, 0, 0, 0, 1919, 0, 0]];
        let workarea = Some(RectPx {
            x: 0,
            y: 28,
            width: 4480,
            height: 1412,
        });

        assert_eq!(
            resolve_monitor_struts(mon_left, root_size, &top_left_panel, &[], workarea),
            StrutsPx {
                top: 28,
                ..Default::default()
            }
        );
        assert_eq!(
            resolve_monitor_struts(mon_right, root_size, &top_left_panel, &[], workarea),
            StrutsPx::default()
        );

        // When no window declares a non-zero strut, fall back to `_NET_WORKAREA`.
        let zero_partial = [[0; 12]];
        assert_eq!(
            resolve_monitor_struts(mon_left, root_size, &zero_partial, &[], workarea),
            StrutsPx {
                top: 28,
                ..Default::default()
            }
        );
    }
}
