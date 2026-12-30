//! Window composition: web views, and native components that bring a
//! visual of their own (`crate::native`), between the content nsh draws
//! below them and the content it draws above them. A component's visual
//! takes a web view's place below: it is stacked and placed the same way.
//!
//! A window without web views or composed components draws its whole tree
//! into its flip-model swap chain ([`crate::render::frame`]) and has no
//! composition at all, except a child of an NSH window (`AppView` embedded
//! in another NSH window), which is composition-shown from creation so
//! that it can later move into its host's tree. Otherwise the first web
//! view or composed component in a surface makes its [`Composition`]: a
//! DirectComposition target on the window, above the window's own swap
//! chain, whose root holds, bottom to top, each web view's visual
//! ([`Portal`], the WebView2 controller's root visual target) and after
//! each of them a layer ([`Layer`]: a DirectComposition surface the size
//! of the window, premultiplied alpha) with what nsh draws after that web
//! view in paint order:
//!
//! ```text
//! top     layer 1       later siblings, modals, dialogs, the dev overlay
//!         web view 1
//!         layer 0       what is painted between the two web views
//!         web view 0
//! bottom  swap chain    everything painted before the first web view
//! ```
//!
//! The tree is still drawn once per frame, in one pass: when the pass
//! reaches a web view it records where the view goes ([`Placement`]) and
//! the next thing it draws switches the context to the next layer
//! ([`crate::render::DrawCx::realize`]). A layer nothing is drawn into is
//! neither drawn nor shown. The web views' visuals are clipped
//! to their clipping ancestors (window pixels) and their own rounded
//! corners, transformed like their views (any affine transform) and faded
//! with their opacity; the root is arranged again only when the order of
//! its visuals changed, and the whole change is one `Commit`.
//!
//! The layers are DirectComposition surfaces: what is drawn into them shows
//! with the `Commit` that arranges the tree, at once with it. A frame that
//! changes how many layers there are, or what lies in which, shows whole as
//! long as only the layers and the tree change. The window's own swap chain
//! presents on its own, though: when the first layers come or the last go,
//! part of its picture moves into them or out of them, and it would show
//! twice or not at all for a frame. That frame goes on screen in two steps,
//! neither of which waits on the window's thread nor draws again
//! ([`Composition::layers_drawn`]):
//!
//! - When the first layers come, the window's swap chain does not present
//!   the picture without what they took until DirectComposition composed the
//!   `Commit` that shows them (a thread waits for it in `DwmFlush`, then the
//!   window paints again). The frame waits in its back buffer: the second
//!   step presents it, unless something new is drawn by then
//!   ([`Composition::finish_change`]).
//! - When the last go, the window's swap chain presents at once, and their
//!   visuals stay at the bottom of the tree with their last pictures until
//!   that `Commit` was composed: the second step takes them out.
//!
//! So for a frame some of it shows twice, and none of it goes missing. The
//! count of layers is compared with the layers the tree shows as such (not
//! those kept), each frame: a change that comes while another waits starts
//! from the tree as it is, keeps what the change before kept (but for the
//! layers that show again), and the window's swap chain still waits for its
//! first layers.
//!
//! A layer is drawn into the texture DirectComposition gives for its
//! surface when the layer starts at its origin (a texture of the layer's
//! own, which may be larger, its size rounded up): under a clip of the
//! layer's size when the texture is larger, so nothing beyond it changes
//! even if another surface shared the texture. When the layer lies elsewhere
//! in a larger texture, it is drawn into a bitmap of the composition's and
//! copied there at its offset: the renderer draws in the window's pixels
//! throughout.
//!
//! The layers' surfaces are made by a surface factory on the thread's
//! Direct2D device, made again after it is lost ([`crate::gfx::generation`]);
//! the DirectComposition device has no rendering device of its own, so it
//! survives a device loss with its tree, web views and portals.
//!
//! The target is in the window's lower composition slot, below its child
//! windows. While a see-through window shows backdrop views
//! (`windows={{ backdrop }}`), it moves to the upper slot, above them, and
//! the lower one holds the system's blur under those views
//! ([`crate::backdrop`]); it moves back after the last one.
//!
//! An embedded `AppView` ([`crate::native`]) shown in a host window has no
//! target of its own while it is shown there: its composition is nested
//! ([`Composition::new_nested`]) under the panel's portal in the host's
//! tree, so its web views and composed components stack inside the panel,
//! under whatever the host draws after it.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        Graphics::{
            Direct2D::{
                Common::{D2D_RECT_F, D2D_SIZE_U},
                ID2D1Bitmap1,
            },
            Direct3D11::{D3D11_BOX, ID3D11Resource},
            DirectComposition::{
                DCompositionCreateDevice2, IDCompositionDesktopDevice, IDCompositionRectangleClip,
                IDCompositionSurface, IDCompositionSurfaceFactory, IDCompositionTarget,
                IDCompositionVisual, IDCompositionVisual2, IDCompositionVisual3,
            },
            Dwm::DwmFlush,
            Dxgi::{
                Common::{
                    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
                },
                CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_SCALING_STRETCH,
                DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIFactory2, IDXGISurface, IDXGISwapChain1,
            },
        },
        UI::WindowsAndMessaging::PostMessageW,
    },
    core::{Interface, Result},
};
use windows_numerics::Matrix3x2;

use crate::gfx::{self, Gfx};

/// Where a frame put a composed item (a web view, a component's visual,
/// [`crate::NativeComponent::placed`]): what its visuals are set to.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Placement {
    /// The item's pixels (its own coordinates times the window's scale) to
    /// window pixels.
    pub matrix: Matrix3x2,
    /// Its size in pixels.
    pub size: (i32, i32),
    /// What its clipping ancestors leave visible (window pixels).
    pub clip: D2D_RECT_F,
    /// Its own corner radii in pixels (clockwise from the top left) when
    /// it clips its content, else zeros.
    pub radii: [f32; 4],
    pub(crate) continuous: bool,
    /// The opacity it is drawn with (its own and its ancestors').
    pub alpha: f32,
}

/// One clipping ancestor's rounded rectangle (window pixels): its bounds
/// and its corner radii (clockwise from the top left).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RoundedClip {
    pub(crate) rect: D2D_RECT_F,
    pub(crate) radii: [f32; 4],
}

impl Placement {
    /// Its window rectangle (pixels) when it is only translated, as
    /// WebView2's bounds (pop-ups and the IME are placed from them).
    #[cfg_attr(not(feature = "webview"), allow(dead_code))]
    pub(crate) fn bounds(&self) -> windows::Win32::Foundation::RECT {
        let left = self.matrix.M31.round() as i32;
        let top = self.matrix.M32.round() as i32;
        windows::Win32::Foundation::RECT {
            left,
            top,
            right: left + self.size.0,
            bottom: top + self.size.1,
        }
    }
}

/// Unique monotonic identifier for each [`Composition`] device instance.
static NEXT_COMPOSITION_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// The DirectComposition tree of one surface's window. Made with its first
/// web view or composed component, or at creation for a transparent
/// window and a child window of an NSH host's
/// ([`crate::window::create`] — kept with the window, and made anew when
/// an embedding is left); a nested tree has no window of its own. A
/// made-for-hosts tree is gone with the last web view or composed
/// component (each [`Portal`], and each composed component's item,
/// holds it).
pub(crate) struct Composition {
    id: u64,
    device: IDCompositionDesktopDevice,
    /// The window, and the target on it: in its lower slot, or in its
    /// upper one while it shows backdrops ([`Composition::backdrops_placed`]).
    /// An invalid window and no target: the tree is nested under a visual
    /// of another window's composition ([`Composition::new_nested`],
    /// `parent`).
    hwnd: HWND,
    target: RefCell<Option<IDCompositionTarget>>,
    /// The visual this tree's root hangs under while nested.
    parent: Option<IDCompositionVisual2>,
    topmost: Cell<bool>,
    root: IDCompositionVisual2,
    /// The layers made so far: layer `i` holds what is drawn after the
    /// `i`-th web view that something is drawn after.
    layers: RefCell<Vec<Layer>>,
    /// The root's visuals as last arranged, bottom to top (with what a
    /// change keeps for now: [`Change::kept`]).
    order: RefCell<Vec<IDCompositionVisual2>>,
    /// A change of the layers not over yet ([`Composition::layers_drawn`]).
    change: RefCell<Option<Change>>,
    /// How many layers the tree shows as such: those the last
    /// [`Composition::arrange`] stacked, not what a change keeps.
    active: Cell<usize>,
    /// What makes the layers' surfaces, on the Direct2D device of the
    /// generation it was made in ([`crate::gfx::generation`]).
    factory: RefCell<Option<(IDCompositionSurfaceFactory, u64)>>,
    /// The draw into a layer's surface under way: one at a time on a
    /// device.
    open: RefCell<Option<Open>>,
    /// What a layer is drawn into when its surface is a part of a larger
    /// texture (the module's documentation).
    scratch: RefCell<Option<Scratch>>,
    /// A transparent window's swap chain, below everything else
    /// ([`Composition::set_base`]).
    base: RefCell<Option<IDCompositionVisual2>>,
    /// The blur under the backdrop views the window shows, and whether it
    /// could not be made in this window (it is not tried again).
    backdrops: RefCell<Option<crate::backdrop::Backdrops>>,
    backdrops_failed: Cell<bool>,
    /// A nested composition's backdrop views were reported (logged once).
    nested_backdrops_logged: Cell<bool>,
    #[cfg(test)]
    release_count: Cell<u32>,
    /// Draws into the scratch bitmap whatever texture a surface is in.
    #[cfg(test)]
    always_copied: Cell<bool>,
    /// The pixels last drawn into each layer, when asked for
    /// ([`Composition::read_layers_for_test`]).
    #[cfg(test)]
    drawn: RefCell<Option<Vec<Option<LayerPixels>>>>,
    /// [`Composition::last_texture_for_test`].
    #[cfg(test)]
    last_texture: Cell<Option<TextureForTest>>,
    /// Fills a texture drawn into directly before the pass does (beyond the
    /// layer too), to see what the pass changes.
    #[cfg(test)]
    fill_textures: Cell<bool>,
}

/// What nsh draws above a web view: a DirectComposition surface the size
/// of the window.
struct Layer {
    visual: IDCompositionVisual2,
    surface: Option<IDCompositionSurface>,
    /// Size in pixels.
    size: (u32, u32),
    /// The device generation `surface` was made in.
    generation: u64,
    /// Monotonic count of surfaces made for this layer, for tests verifying
    /// they are made again without depending on COM heap address reuse.
    #[cfg(test)]
    surface_allocs: u64,
}

/// The draw into a layer's surface under way ([`Composition::begin_layer`]).
struct Open {
    surface: IDCompositionSurface,
    /// What it is drawn into: the surface's texture, or the scratch bitmap.
    target: ID2D1Bitmap1,
    /// When it is drawn into the scratch bitmap: the texture the surface is
    /// a part of, and where it lies in it.
    copy: Option<(ID3D11Resource, windows::Win32::Foundation::POINT)>,
    /// Size in pixels.
    size: (u32, u32),
    /// Drawn into a texture larger than the layer, under a clip of its size
    /// ([`Composition::layer_clip`]).
    clip: bool,
    #[cfg(test)]
    index: usize,
}

/// The bitmap a layer is drawn into when its surface is a part of a larger
/// texture ([`Composition::scratch`]).
struct Scratch {
    bitmap: ID2D1Bitmap1,
    size: (u32, u32),
    scale: f32,
    generation: u64,
}

/// A change of the layers shown in two steps ([`Composition::layers_drawn`]):
/// the first one in the frame it is drawn, the second once DirectComposition
/// composed it.
struct Change {
    /// Set by the thread that waits for the composition.
    composed: Arc<AtomicBool>,
    /// The window that paints again then.
    hwnd: HWND,
    /// The wait started (after the first step's `Commit`).
    waiting: bool,
    /// The window's own swap chain presents in the second step: the first
    /// layers took part of its picture.
    window_later: bool,
    /// The visuals of the layers that went, kept at the bottom of the tree
    /// with their last pictures until the second step: what they showed went
    /// into the window's swap chain.
    kept: Vec<IDCompositionVisual2>,
}

/// Paints `hwnd` again once DirectComposition composed what was committed
/// before (`DwmFlush`, on a thread of its own: the window's never waits),
/// setting `composed` first.
fn after_composition(hwnd: HWND, composed: Arc<AtomicBool>) {
    let hwnd = hwnd.0 as isize;
    let wake = move |composed: &AtomicBool| {
        composed.store(true, Ordering::Release);
        // SAFETY: posting to a window of another thread is allowed; a
        // destroyed one just fails.
        let _ = unsafe {
            PostMessageW(
                Some(HWND(hwnd as *mut _)),
                crate::window::WM_NSH_PAINT,
                WPARAM(0),
                LPARAM(0),
            )
        };
    };
    let waited = composed.clone();
    let spawned = std::thread::Builder::new()
        .name("nsh-composed".into())
        .spawn(move || {
            // SAFETY: a plain call; it returns once DWM composed the
            // updates outstanding when it was made, the `Commit` before it
            // among them.
            if let Err(err) = unsafe { DwmFlush() } {
                log::debug!("compose: waiting for a composition failed: {err}");
            }
            wake(&waited);
        });
    if let Err(err) = spawned {
        // The second step comes with the next paint instead.
        log::warn!("compose: no thread to wait for a composition: {err}");
        wake(&composed);
    }
}

impl Composition {
    /// A composition for `hwnd` (above its swap chain, below its child
    /// windows).
    pub(crate) fn new(hwnd: HWND) -> Result<Rc<Composition>> {
        // SAFETY: plain DirectComposition calls on objects made here; no
        // rendering device (the layers' surfaces come from a factory on the
        // Direct2D device, [`Composition::prepare_layer`]).
        unsafe {
            let device: IDCompositionDesktopDevice = DCompositionCreateDevice2(None)?;
            let target = device.CreateTargetForHwnd(hwnd, false)?;
            let root = device.CreateVisual()?;
            target.SetRoot(&root)?;
            device.Commit()?;
            Ok(Self::made(device, hwnd, Some(target), None, root))
        }
    }

    /// A composition with no window of its own: its root hangs under
    /// `parent`, a visual of `host`'s device (an embedded surface's tree
    /// inside its host window's, [`crate::surface::Surface::embed_under`]).
    /// Its layers, portals and base swap chain are made on that device and
    /// stacked by [`Composition::arrange`] as any composition's are.
    pub(crate) fn new_nested(
        host: &Composition,
        parent: &IDCompositionVisual2,
    ) -> Result<Rc<Composition>> {
        // SAFETY: plain calls on the host's live device and tree.
        unsafe {
            let device = host.device.clone();
            let root = device.CreateVisual()?;
            parent.AddVisual(&root, true, None)?;
            if let Err(err) = device.Commit() {
                let _ = parent.RemoveVisual(&root);
                return Err(err);
            }
            Ok(Self::made(
                device,
                HWND::default(),
                None,
                Some(parent.clone()),
                root,
            ))
        }
    }

    fn made(
        device: IDCompositionDesktopDevice,
        hwnd: HWND,
        target: Option<IDCompositionTarget>,
        parent: Option<IDCompositionVisual2>,
        root: IDCompositionVisual2,
    ) -> Rc<Composition> {
        Rc::new(Composition {
            id: NEXT_COMPOSITION_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            device,
            hwnd,
            target: RefCell::new(target),
            parent,
            topmost: Cell::new(false),
            root,
            layers: RefCell::default(),
            order: RefCell::default(),
            change: RefCell::default(),
            active: Cell::new(0),
            factory: RefCell::default(),
            open: RefCell::default(),
            scratch: RefCell::default(),
            base: RefCell::default(),
            backdrops: RefCell::default(),
            backdrops_failed: Cell::new(false),
            nested_backdrops_logged: Cell::new(false),
            #[cfg(test)]
            release_count: Cell::new(0),
            #[cfg(test)]
            always_copied: Cell::new(false),
            #[cfg(test)]
            drawn: RefCell::default(),
            #[cfg(test)]
            last_texture: Cell::new(None),
            #[cfg(test)]
            fill_textures: Cell::new(false),
        })
    }

    /// Takes this tree out of its window (or out of its parent visual,
    /// nested): nothing of it shows until it is put back.
    pub(crate) fn detach(&self) {
        // SAFETY: plain calls on the live tree, on its thread.
        unsafe {
            if let Some(target) = self.target.borrow().as_ref() {
                let _ = target.SetRoot(None);
            } else if let Some(parent) = &self.parent {
                let _ = parent.RemoveVisual(&self.root);
            }
            let _ = self.device.Commit();
        }
    }

    /// Whether this tree is nested under another composition's visual
    /// ([`Composition::new_nested`]) rather than on a window of its own.
    #[cfg(test)]
    pub(crate) fn nested(&self) -> bool {
        self.parent.is_some()
    }

    /// Makes layer `index` and its surface, at `size` pixels (made again at
    /// another size or after a device loss), for the frame to draw into
    /// ([`Composition::begin_layer`]).
    pub(crate) fn prepare_layer(&self, gfx: &Gfx, index: usize, size: (u32, u32)) -> Result<()> {
        let mut layers = self.layers.borrow_mut();
        while layers.len() <= index {
            // SAFETY: a plain call on the live device.
            let visual = unsafe { self.device.CreateVisual()? };
            layers.push(Layer {
                visual,
                surface: None,
                size: (0, 0),
                generation: 0,
                #[cfg(test)]
                surface_allocs: 0,
            });
        }
        let layer = &mut layers[index];
        let size = (size.0.max(1), size.1.max(1));
        let generation = gfx::generation();
        if layer.surface.is_some() && layer.size == size && layer.generation == generation {
            return Ok(());
        }
        let factory = self.factory(gfx)?;
        // SAFETY: plain calls on live objects of this thread; the surface
        // shows with the frame's `Commit`, drawn by then.
        let surface = unsafe {
            let surface = factory.CreateSurface(
                size.0,
                size.1,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_ALPHA_MODE_PREMULTIPLIED,
            )?;
            layer.visual.SetContent(&surface)?;
            surface
        };
        layer.surface = Some(surface);
        layer.size = size;
        layer.generation = generation;
        #[cfg(test)]
        {
            layer.surface_allocs += 1;
        }
        Ok(())
    }

    /// The surface factory on the thread's Direct2D device (made again
    /// after a device loss).
    fn factory(&self, gfx: &Gfx) -> Result<IDCompositionSurfaceFactory> {
        let mut factory = self.factory.borrow_mut();
        let generation = gfx::generation();
        if let Some((made, made_in)) = &*factory
            && *made_in == generation
        {
            return Ok(made.clone());
        }
        // SAFETY: a plain call on the live devices.
        let made = unsafe { self.device.CreateSurfaceFactory(&gfx.device)? };
        *factory = Some((made.clone(), generation));
        Ok(made)
    }

    /// Ends the draw into a layer begun before, and begins the one into
    /// layer `index` (made by [`Composition::prepare_layer`]): the bitmap
    /// at `scale` to draw the whole of it into, all of its pixels (none of
    /// the last frame's are kept), and no more than them: when the bitmap is
    /// larger, under the clip [`Composition::layer_clip`] gives.
    /// [`Composition::end_layer`] ends it, once the drawing into that bitmap
    /// ended.
    pub(crate) fn begin_layer(&self, gfx: &Gfx, index: usize, scale: f32) -> Result<ID2D1Bitmap1> {
        self.end_layer(gfx)?;
        let (surface, size) = {
            let layers = self.layers.borrow();
            match layers.get(index) {
                Some(Layer {
                    surface: Some(surface),
                    size,
                    ..
                }) => (surface.clone(), *size),
                _ => {
                    return Err(windows::core::Error::from_hresult(
                        windows::Win32::Foundation::E_UNEXPECTED,
                    ));
                }
            }
        };
        let mut at = windows::Win32::Foundation::POINT::default();
        // SAFETY: a plain call on a live surface of this device, no other
        // being drawn into (ended above); `EndDraw` follows below or in
        // `end_layer`.
        let texture: IDXGISurface = unsafe { surface.BeginDraw(None, &mut at)? };
        let drawn = (|| {
            // SAFETY: plain calls on the texture just given, and the live
            // context.
            unsafe {
                let desc = texture.GetDesc()?;
                let own = at.x == 0 && at.y == 0 && desc.Width >= size.0 && desc.Height >= size.1;
                #[cfg(test)]
                self.last_texture.set(Some(TextureForTest {
                    own,
                    at: (at.x, at.y),
                    size: (desc.Width, desc.Height),
                }));
                #[cfg(test)]
                let own = own && !self.always_copied.get();
                if own {
                    let target = gfx.dc.CreateBitmapFromDxgiSurface(
                        &texture,
                        Some(&gfx::target_properties(scale, true)),
                    )?;
                    #[cfg(test)]
                    if self.fill_textures.get() {
                        fill_for_test(gfx, &target);
                    }
                    Ok((target, None))
                } else {
                    let target = self.scratch(gfx, size, scale)?;
                    Ok((target, Some((texture.cast::<ID3D11Resource>()?, at))))
                }
            }
        })();
        match drawn {
            Ok((target, copy)) => {
                // SAFETY: a plain call on a live bitmap.
                let pixels = unsafe { target.GetPixelSize() };
                *self.open.borrow_mut() = Some(Open {
                    surface,
                    target: target.clone(),
                    copy,
                    size,
                    clip: (pixels.width, pixels.height) != size,
                    #[cfg(test)]
                    index,
                });
                Ok(target)
            }
            Err(err) => {
                // SAFETY: closes the draw begun above.
                let _ = unsafe { surface.EndDraw() };
                Err(err)
            }
        }
    }

    /// The size in pixels to clip the drawing into the layer begun last to,
    /// from its origin, when its bitmap is larger: pushed under all else the
    /// pass pushes, and popped before its `EndDraw`.
    pub(crate) fn layer_clip(&self) -> Option<(u32, u32)> {
        self.open
            .borrow()
            .as_ref()
            .filter(|open| open.clip)
            .map(|open| open.size)
    }

    /// Ends the draw into the layer begun last, if one is (the drawing into
    /// its bitmap ended): what was drawn into it shows with the next
    /// `Commit`.
    pub(crate) fn end_layer(&self, gfx: &Gfx) -> Result<()> {
        let Some(open) = self.open.borrow_mut().take() else {
            return Ok(());
        };
        #[cfg(test)]
        self.read_back(gfx, &open);
        let copied = match &open.copy {
            // SAFETY: COM calls on live objects of this thread: both hold
            // pixels of the same format, the drawing into the bitmap ended,
            // and the box lies in it, and at `at` in the texture.
            Some((texture, at)) => unsafe {
                open.target
                    .GetSurface()
                    .and_then(|bitmap| bitmap.cast::<ID3D11Resource>())
                    .and_then(|from| {
                        let area = D3D11_BOX {
                            left: 0,
                            top: 0,
                            front: 0,
                            right: open.size.0,
                            bottom: open.size.1,
                            back: 1,
                        };
                        gfx.d3d.GetImmediateContext()?.CopySubresourceRegion(
                            texture,
                            0,
                            at.x as u32,
                            at.y as u32,
                            0,
                            &from,
                            0,
                            Some(&area),
                        );
                        Ok(())
                    })
            },
            None => Ok(()),
        };
        drop(open.target);
        drop(open.copy);
        // SAFETY: closes the draw `begin_layer` began.
        let ended = unsafe { open.surface.EndDraw() };
        copied.and(ended)
    }

    /// The bitmap of `size` pixels at `scale` a layer whose surface is a
    /// part of a larger texture is drawn into, before it is copied there.
    fn scratch(&self, gfx: &Gfx, size: (u32, u32), scale: f32) -> Result<ID2D1Bitmap1> {
        let mut scratch = self.scratch.borrow_mut();
        let generation = gfx::generation();
        if let Some(s) = &*scratch
            && s.size == size
            && (s.scale - scale).abs() <= f32::EPSILON
            && s.generation == generation
        {
            return Ok(s.bitmap.clone());
        }
        *scratch = None;
        // SAFETY: a COM call on the live context with valid properties.
        let bitmap = unsafe {
            gfx.dc.CreateBitmap(
                D2D_SIZE_U {
                    width: size.0,
                    height: size.1,
                },
                None,
                0,
                &gfx::target_properties(scale, true),
            )?
        };
        *scratch = Some(Scratch {
            bitmap: bitmap.clone(),
            size,
            scale,
            generation,
        });
        Ok(bitmap)
    }

    /// Its device, on which composed components make their visuals.
    pub(crate) fn device(&self) -> &IDCompositionDesktopDevice {
        &self.device
    }

    /// The frame of `hwnd` drew the first `used` layers: whether the
    /// window's own swap chain presents its part of the frame now (false:
    /// once the layers show, as `hwnd` paints again:
    /// [`Composition::finish_change`]).
    ///
    /// When the first layers come or the last go, the frame goes on screen
    /// in two steps (the module's documentation): the window's swap chain
    /// waits, or the visuals of the layers that went stay at the bottom.
    pub(crate) fn layers_drawn(&self, used: usize, hwnd: HWND) -> bool {
        // A change composed: this frame is its second step, arranged
        // without what it kept.
        if self.composed() {
            self.change.take();
        }
        let shown = self.active.get();
        if shown == used {
            return self
                .change
                .borrow()
                .as_ref()
                .is_none_or(|c| !c.window_later);
        }
        // The layers change, from what the tree shows now. What a change
        // before keeps is kept until this one is composed, but for the
        // layers that show again: their pictures change in this `Commit`.
        let layers = self.layers.borrow();
        let before = self.change.take();
        let window_later =
            used > 0 && (shown == 0 || before.as_ref().is_some_and(|c| c.window_later));
        let mut kept = before.map_or_else(Vec::new, |c| c.kept);
        kept.retain(|k| {
            !layers
                .iter()
                .take(used)
                .any(|l| l.visual.as_raw() == k.as_raw())
        });
        if used == 0 {
            // What they showed went into the window's swap chain, which
            // presents now.
            kept.extend(layers.iter().take(shown).map(|l| l.visual.clone()));
        }
        if window_later || !kept.is_empty() {
            *self.change.borrow_mut() = Some(Change {
                composed: Arc::default(),
                hwnd,
                waiting: false,
                window_later,
                kept,
            });
        }
        !window_later
    }

    /// The second step of a change of the layers DirectComposition
    /// composed, in a frame with nothing new to draw: what it kept leaves
    /// the tree, and whether the window's own swap chain presents now the
    /// frame its first step drew (in the back buffer still). `None`: no
    /// change was composed.
    pub(crate) fn finish_change(&self) -> Option<bool> {
        if !self.composed() {
            return None;
        }
        let change = self.change.take()?;
        if !change.kept.is_empty() {
            self.order
                .borrow_mut()
                .retain(|v| !change.kept.iter().any(|k| k.as_raw() == v.as_raw()));
            // SAFETY: plain calls on the live tree, on its thread.
            unsafe {
                for visual in &change.kept {
                    let _ = self.root.RemoveVisual(visual);
                }
                if let Err(err) = self.device.Commit() {
                    log::warn!("compose: commit failed: {err}");
                }
            }
        }
        Some(change.window_later)
    }

    /// A change of the layers is under way and DirectComposition composed
    /// its first step.
    fn composed(&self) -> bool {
        self.change
            .borrow()
            .as_ref()
            .is_some_and(|c| c.composed.load(Ordering::Acquire))
    }

    /// Monotonic identifier unique to this DirectComposition instance.
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    /// Stacks the web views' visuals (bottom to top) with the layers drawn
    /// this frame: `layers[i]` is how many web views are below layer `i`.
    /// Entries that are `None` (an item not yet bound to this window) keep
    /// their index for layer ordering without inserting a foreign visual.
    /// Commits the frame's changes (the visuals' placements too).
    pub(crate) fn arrange(&self, portals: &[Option<IDCompositionVisual2>], layers: &[usize]) {
        let mut change = self.change.borrow_mut();
        let order: Vec<IDCompositionVisual2> = {
            let made = self.layers.borrow();
            let mut out = Vec::with_capacity(portals.len() + layers.len());
            // What a change keeps, at the bottom, over the window's own swap
            // chain: until it is composed.
            if let Some(c) = change
                .as_ref()
                .filter(|c| !c.composed.load(Ordering::Acquire))
            {
                out.extend(c.kept.iter().cloned());
            }
            let mut next = 0;
            for (i, portal) in portals.iter().enumerate() {
                if let Some(portal) = portal {
                    out.push(portal.clone());
                }
                while next < layers.len() && layers[next] <= i + 1 {
                    if let Some(l) = made.get(next) {
                        out.push(l.visual.clone());
                    }
                    next += 1;
                }
            }
            // Layers above web views that were dropped (in a subtree drawn
            // with perspective) go on top.
            out.extend(
                made.iter()
                    .take(layers.len())
                    .skip(next)
                    .map(|l| l.visual.clone()),
            );
            self.active.set(layers.len().min(made.len()));
            out
        };
        let same = {
            let old = self.order.borrow();
            old.len() == order.len()
                && old
                    .iter()
                    .zip(&order)
                    .all(|(a, b)| a.as_raw() == b.as_raw())
        };
        // SAFETY: plain calls on the live tree, on its thread.
        unsafe {
            if !same {
                let _ = self.root.RemoveAllVisuals();
                let base = self.base.borrow();
                let mut below: Option<&IDCompositionVisual> = None;
                if let Some(base) = &*base {
                    let _ = self.root.AddVisual(base, true, None);
                    below = Some(base);
                }
                for visual in &order {
                    // Above the one added before it: with no reference,
                    // `insertAbove` puts a visual below all its siblings.
                    let _ = self.root.AddVisual(visual, true, below);
                    below = Some(visual);
                }
                *self.order.borrow_mut() = order;
            }
            if let Err(err) = self.device.Commit() {
                log::warn!("compose: commit failed: {err}");
            }
        }
        // A change's first step is committed: its second waits for it.
        if let Some(c) = change.as_mut().filter(|c| !c.waiting) {
            c.waiting = true;
            after_composition(c.hwnd, c.composed.clone());
        }
    }

    /// Whether its tree holds what [`Composition::arrange`] put there, or a
    /// change of its layers is not over: a frame that composes nothing still
    /// arranges it, to take out what a change kept.
    pub(crate) fn holds_arranged(&self) -> bool {
        !self.order.borrow().is_empty() || self.change.borrow().is_some()
    }

    /// How many visuals the last `arrange` put in the tree.
    #[cfg(test)]
    pub(crate) fn arranged_count(&self) -> usize {
        self.order.borrow().len()
    }

    /// Shows `swap` (a transparent window's own swap chain, made again
    /// after a device loss) at the bottom of the tree, below the web views
    /// and their layers.
    pub(crate) fn set_base(&self, swap: &IDXGISwapChain1) -> Result<()> {
        let mut base = self.base.borrow_mut();
        // SAFETY: plain calls on the live device and tree, on its thread.
        unsafe {
            let visual = match &*base {
                Some(v) => v.clone(),
                None => {
                    let v = self.device.CreateVisual()?;
                    // With no reference, `insertAbove` puts it below all
                    // its siblings.
                    self.root.AddVisual(&v, true, None)?;
                    *base = Some(v.clone());
                    v
                }
            };
            visual.SetContent(swap)?;
            self.device.Commit()
        }
    }

    /// A swap chain is shown at the bottom ([`Composition::set_base`]).
    #[cfg(test)]
    pub(crate) fn has_base(&self) -> bool {
        self.base.borrow().is_some()
    }

    /// Shows the system's blur under the backdrop views a frame drew, at
    /// `at` ([`crate::backdrop`]): with the first, the target moves to the
    /// window's upper slot and the blur takes the lower one; after the
    /// last, the target moves back. A window where the blur cannot be made
    /// shows none from then on, its views' own backgrounds as before.
    pub(crate) fn backdrops_placed(&self, at: &[Placement]) {
        // A nested tree has no window slots to move between: its backdrop
        // views show no blur, logged once like a blur that cannot be made.
        if self.parent.is_some() {
            if !at.is_empty() && !self.nested_backdrops_logged.replace(true) {
                log::warn!("compose: no backdrop in a nested composition");
            }
            return;
        }
        let mut backdrops = self.backdrops.borrow_mut();
        if at.is_empty() {
            if backdrops.is_some() {
                // Closes the blur's target first: the tree goes back to its slot.
                *backdrops = None;
                self.move_down();
            }
            return;
        }
        if backdrops.is_none() {
            if self.backdrops_failed.get() {
                return;
            }
            match self
                .set_topmost(true)
                .and_then(|()| crate::backdrop::Backdrops::new(self.hwnd))
            {
                Ok(b) => *backdrops = Some(b),
                Err(err) => {
                    drop(backdrops);
                    self.give_up(&err);
                    return;
                }
            }
        }
        if let Some(b) = backdrops.as_mut()
            && let Err(err) = b.place(at)
        {
            *backdrops = None;
            drop(backdrops);
            self.give_up(&err);
        }
    }

    /// A blur that could not be made or placed: logged once, not tried
    /// again in this window, and the tree goes back below the child windows.
    fn give_up(&self, err: &windows::core::Error) {
        log::warn!("compose: no backdrop in this window: {err}");
        self.backdrops_failed.set(true);
        self.move_down();
    }

    fn move_down(&self) {
        if let Err(err) = self.set_topmost(false) {
            log::warn!("compose: target not moved back below child windows: {err}");
        }
    }

    /// The window shows backdrops: its frames are drawn whole, as they
    /// find where the views are.
    pub(crate) fn has_backdrops(&self) -> bool {
        self.backdrops.borrow().is_some()
    }

    /// The target is in the window's upper slot.
    #[cfg(test)]
    pub(crate) fn topmost(&self) -> bool {
        self.topmost.get()
    }

    /// Moves the tree to a target in the window's upper slot (`topmost`),
    /// above its child windows, or its lower one, in one commit.
    fn set_topmost(&self, topmost: bool) -> Result<()> {
        if self.topmost.get() == topmost {
            return Ok(());
        }
        // SAFETY: plain calls on the live device, targets and tree, on
        // their thread; the old target is released once the root moved.
        unsafe {
            let old = self.target.borrow().clone();
            let Some(old) = old else {
                return Ok(());
            };
            let target = self.device.CreateTargetForHwnd(self.hwnd, topmost)?;
            old.SetRoot(None)?;
            if let Err(err) = target
                .SetRoot(&self.root)
                .and_then(|()| self.device.Commit())
            {
                // The tree stays where it was rather than leave the window empty.
                let _ = target.SetRoot(None);
                let _ = old.SetRoot(&self.root);
                return Err(err);
            }
            *self.target.borrow_mut() = Some(target);
        }
        self.topmost.set(topmost);
        Ok(())
    }

    /// Drops what lives on the lost device (the layers' surfaces and what
    /// makes them).
    pub(crate) fn device_lost(&self) {
        if let Some(open) = self.open.borrow_mut().take() {
            // SAFETY: closes a draw left open.
            let _ = unsafe { open.surface.EndDraw() };
        }
        self.factory.borrow_mut().take();
        self.scratch.borrow_mut().take();
        for layer in self.layers.borrow_mut().iter_mut() {
            layer.surface = None;
            // SAFETY: a plain call on a live visual.
            let _ = unsafe { layer.visual.SetContent(None) };
        }
    }

    /// Detaches the base swap chain and drops the layers' surfaces (e.g.
    /// while a window is hidden or minimized) so DWM and DXGI release their
    /// buffers until the window paints again.
    pub(crate) fn release_surfaces(&self) {
        #[cfg(test)]
        self.release_count.set(self.release_count.get() + 1);
        let mut changed = false;
        if let Some(base) = self.base.borrow().as_ref() {
            // SAFETY: a plain call on a live visual.
            let _ = unsafe { base.SetContent(None) };
            changed = true;
        }
        self.scratch.borrow_mut().take();
        for layer in self.layers.borrow_mut().iter_mut() {
            if layer.surface.take().is_some() {
                // SAFETY: a plain call on a live visual.
                let _ = unsafe { layer.visual.SetContent(None) };
                changed = true;
            }
        }
        if changed {
            // SAFETY: a plain call on the live device.
            let _ = unsafe { self.device.Commit() };
        }
    }

    #[cfg(test)]
    pub(crate) fn release_count_for_test(&self) -> u32 {
        self.release_count.get()
    }

    #[cfg(test)]
    pub(crate) fn order_len_for_test(&self) -> usize {
        self.order.borrow().len()
    }

    /// Returns `(has_surface, surface_alloc_id)` for overlay layer `index`.
    #[cfg(test)]
    pub(crate) fn layer_state_for_test(&self, index: usize) -> Option<(bool, Option<u64>)> {
        let layers = self.layers.borrow();
        let layer = layers.get(index)?;
        Some((
            layer.surface.is_some(),
            layer.surface.as_ref().map(|_| layer.surface_allocs),
        ))
    }

    /// Keeps the pixels of each layer's bitmap from now on, as the pass
    /// leaves them, for [`Composition::layer_pixels_for_test`]; with
    /// `copied`, drawn into the scratch bitmap whatever texture the surface
    /// is in; with `filled`, a texture drawn into directly is filled green
    /// first, beyond the layer too.
    #[cfg(test)]
    pub(crate) fn read_layers_for_test(&self, copied: bool, filled: bool) {
        self.always_copied.set(copied);
        self.fill_textures.set(filled);
        *self.drawn.borrow_mut() = Some(Vec::new());
    }

    /// The pixels of layer `index`'s bitmap when it was drawn last (BGRA,
    /// premultiplied, all of the bitmap: a texture may be larger than the
    /// layer), and its width ([`Composition::read_layers_for_test`]).
    #[cfg(test)]
    pub(crate) fn layer_pixels_for_test(&self, index: usize) -> Option<LayerPixels> {
        self.drawn.borrow().as_ref()?.get(index)?.clone()
    }

    /// For the surface of the layer drawn last: whether the texture
    /// DirectComposition gave starts it at its origin (it is drawn into
    /// directly; into the scratch bitmap otherwise), where in the texture
    /// the surface lies, and the texture's size.
    #[cfg(test)]
    pub(crate) fn last_texture_for_test(&self) -> Option<TextureForTest> {
        self.last_texture.get()
    }

    /// Records what was drawn into `open`'s bitmap, when asked to.
    #[cfg(test)]
    fn read_back(&self, gfx: &Gfx, open: &Open) {
        use windows::Win32::Graphics::Direct2D::{
            D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_CPU_READ, D2D1_BITMAP_PROPERTIES1,
            D2D1_MAP_OPTIONS_READ,
        };

        let mut drawn = self.drawn.borrow_mut();
        let Some(drawn) = drawn.as_mut() else {
            return;
        };
        // SAFETY: a plain call on a live bitmap.
        let whole = unsafe { open.target.GetPixelSize() };
        let (w, h) = (whole.width, whole.height);
        let props = D2D1_BITMAP_PROPERTIES1 {
            bitmapOptions: D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..gfx::target_properties(1.0, true)
        };
        // SAFETY: COM calls on live objects; the mapped rows are read within
        // the bitmap's pitch and height, and unmapped before returning.
        let pixels = unsafe {
            gfx.dc
                .CreateBitmap(
                    D2D_SIZE_U {
                        width: w,
                        height: h,
                    },
                    None,
                    0,
                    &props,
                )
                .and_then(|read| {
                    let area = windows::Win32::Graphics::Direct2D::Common::D2D_RECT_U {
                        left: 0,
                        top: 0,
                        right: w,
                        bottom: h,
                    };
                    read.CopyFromBitmap(None, &open.target, Some(&area))?;
                    let map = read.Map(D2D1_MAP_OPTIONS_READ)?;
                    let mut out = Vec::with_capacity((w * h * 4) as usize);
                    for row in 0..h as usize {
                        let start = map.bits.add(row * map.pitch as usize);
                        out.extend_from_slice(std::slice::from_raw_parts(start, w as usize * 4));
                    }
                    read.Unmap()?;
                    Ok((out, w))
                })
                .ok()
        };
        if drawn.len() <= open.index {
            drawn.resize(open.index + 1, None);
        }
        drawn[open.index] = pixels;
    }

    /// Waits for DWM to process committed DirectComposition updates.
    #[cfg(test)]
    pub(crate) fn wait_for_commit_for_test(&self) {
        // SAFETY: plain call on the live DirectComposition device.
        let _ = unsafe { self.device.WaitForCommitCompletion() };
    }

    /// Detaches overlay layer `index`'s visual from its surface without
    /// dropping it (for negative-control pixel verification of detached
    /// composition visuals).
    #[cfg(test)]
    pub(crate) fn detach_layer_visual_for_test(&self, index: usize) {
        let layers = self.layers.borrow();
        if let Some(layer) = layers.get(index) {
            // SAFETY: plain calls on the live visual and device.
            unsafe {
                let _ = layer.visual.SetContent(None);
                let _ = self.device.Commit();
            }
        }
    }
}

/// What DirectComposition gave the surface of the layer drawn last
/// ([`Composition::last_texture_for_test`]).
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TextureForTest {
    /// The layer starts at the texture's origin: it is drawn into directly
    /// (into the scratch bitmap otherwise).
    pub(crate) own: bool,
    /// Where in the texture the surface lies.
    pub(crate) at: (i32, i32),
    /// The texture's size.
    pub(crate) size: (u32, u32),
}

/// A layer's bitmap's pixels (BGRA, premultiplied) and its width
/// ([`Composition::layer_pixels_for_test`]).
#[cfg(test)]
type LayerPixels = (Vec<u8>, u32);

/// Fills all of `target` green ([`Composition::read_layers_for_test`]).
#[cfg(test)]
fn fill_for_test(gfx: &Gfx, target: &ID2D1Bitmap1) {
    use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

    let green = D2D1_COLOR_F {
        r: 0.0,
        g: 1.0,
        b: 0.0,
        a: 1.0,
    };
    // SAFETY: COM calls on the live context, outside any drawing (between a
    // pass's targets), the previous target set again after.
    unsafe {
        let previous = gfx.dc.GetTarget().ok();
        gfx.dc.SetTarget(target);
        gfx.dc.BeginDraw();
        gfx.dc.Clear(Some(&green));
        let _ = gfx.dc.EndDraw(None, None);
        gfx.dc.SetTarget(previous.as_ref());
    }
}

/// A swap chain for composition of `size` pixels, premultiplied, made with
/// `flags` (a window's base: [`gfx::SWAP_CHAIN_FLAGS`], paced).
pub(crate) fn composition_swap_chain(
    gfx: &Gfx,
    size: (u32, u32),
    flags: DXGI_SWAP_CHAIN_FLAG,
) -> Result<IDXGISwapChain1> {
    // SAFETY: plain factory creation.
    let factory: IDXGIFactory2 = unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))? };
    let desc = DXGI_SWAP_CHAIN_DESC1 {
        Width: size.0,
        Height: size.1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        Stereo: false.into(),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        Scaling: DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
        Flags: flags.0 as u32,
    };
    // SAFETY: a valid description on the live device.
    unsafe { factory.CreateSwapChainForComposition(&gfx.d3d, &desc, None) }
}

/// A web view's visuals: an outer one with its ancestors' clip (window
/// pixels) and its opacity, holding an inner one with its transform and
/// rounded corners, which WebView2 draws the page into. Between them hang
/// one clipped visual per rounded clipping ancestor, so an ancestor's
/// corners cut the page as they cut nsh's own drawing.
#[cfg_attr(not(feature = "webview"), allow(dead_code))]
pub(crate) struct Portal {
    /// Kept while the web view lives: the window composes while it has one.
    _composition: Rc<Composition>,
    outer: IDCompositionVisual2,
    inner: IDCompositionVisual2,
    corners: IDCompositionRectangleClip,
    /// The ancestor-clip visuals between `outer` and `inner`, made as
    /// placements first need them and kept (disabled past the last one a
    /// placement uses).
    clips: RefCell<Vec<(IDCompositionVisual2, IDCompositionRectangleClip)>>,
    /// Making more ancestor-clip visuals failed (logged once): no
    /// further growth is tried for this portal.
    clips_failed: Cell<bool>,
    /// What was applied last (placement and its ancestors' clips).
    applied: RefCell<Option<(Placement, Rc<[RoundedClip]>)>>,
}

#[cfg_attr(not(feature = "webview"), allow(dead_code))]
impl Portal {
    /// Visuals in `composition` for a web view.
    pub(crate) fn new(composition: Rc<Composition>) -> Result<Portal> {
        // SAFETY: plain calls on the live device and the visuals made here.
        unsafe {
            let device = &composition.device;
            let outer = device.CreateVisual()?;
            let inner = device.CreateVisual()?;
            let corners = device.CreateRectangleClip()?;
            inner.SetClip(&corners)?;
            outer.AddVisual(&inner, true, None)?;
            Ok(Portal {
                outer,
                inner,
                corners,
                clips: RefCell::default(),
                clips_failed: Cell::new(false),
                applied: RefCell::default(),
                _composition: composition,
            })
        }
    }

    /// The visual WebView2 draws into (its root visual target).
    pub(crate) fn target(&self) -> &IDCompositionVisual2 {
        &self.inner
    }

    /// The visual the composition stacks.
    pub(crate) fn visual(&self) -> &IDCompositionVisual2 {
        &self.outer
    }

    /// Commits the composition after WebView2 took the target
    /// (`SetRootVisualTarget`): the page shows only once the device
    /// commits, and a window that draws no new frame (a static page,
    /// nothing animating) would otherwise never commit it.
    pub(crate) fn commit(&self) {
        // SAFETY: a plain call on the live device, on its thread.
        if let Err(err) = unsafe { self._composition.device.Commit() } {
            log::warn!("compose: commit failed: {err}");
        }
    }

    /// Puts the visuals at `p` under its clipping ancestors' rounded
    /// rectangles `clips` (committed by [`Composition::arrange`]).
    pub(crate) fn place(&self, p: &Placement, clips: &[RoundedClip]) {
        if self
            .applied
            .borrow()
            .as_ref()
            .is_some_and(|(old, old_clips)| old == p && old_clips.as_ref() == clips)
        {
            return;
        }
        // Recorded below, after applying: a placement whose clip visuals
        // could not be made is tried again at the next frame.
        let clips_done = self.place_clips(clips);
        let (w, h) = (p.size.0 as f32, p.size.1 as f32);
        // SAFETY: plain calls on the live visuals, on their thread.
        unsafe {
            let _ = self.inner.SetTransform2(&p.matrix);
            Self::set_clip(
                &self.corners,
                &D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: w,
                    bottom: h,
                },
                p.radii,
            );
            let _ = self.outer.SetClip2(&p.clip);
            if let Ok(v) = self.outer.cast::<IDCompositionVisual3>() {
                let _ = v.SetOpacity2(p.alpha.clamp(0.0, 1.0));
            }
        }
        if clips_done {
            *self.applied.borrow_mut() = Some((*p, Rc::from(clips)));
        } else {
            // The visuals already moved: no stale record may survive.
            *self.applied.borrow_mut() = None;
        }
    }

    fn set_clip(clip: &IDCompositionRectangleClip, rect: &D2D_RECT_F, radii: [f32; 4]) {
        // SAFETY: plain calls on a live clip, on its thread.
        unsafe {
            let _ = clip.SetLeft2(rect.left);
            let _ = clip.SetTop2(rect.top);
            let _ = clip.SetRight2(rect.right);
            let _ = clip.SetBottom2(rect.bottom);
            let [tl, tr, br, bl] = radii;
            let _ = clip.SetTopLeftRadiusX2(tl);
            let _ = clip.SetTopLeftRadiusY2(tl);
            let _ = clip.SetTopRightRadiusX2(tr);
            let _ = clip.SetTopRightRadiusY2(tr);
            let _ = clip.SetBottomRightRadiusX2(br);
            let _ = clip.SetBottomRightRadiusY2(br);
            let _ = clip.SetBottomLeftRadiusX2(bl);
            let _ = clip.SetBottomLeftRadiusY2(bl);
        }
    }

    /// Puts the ancestor-clip visuals between `outer` and `inner` at
    /// `clips` (window pixels; identities: no transform of their own):
    /// made as a placement first needs more of them than any before it,
    /// and disabled (an unbounded clip) past the last one it uses.
    fn place_clips(&self, clips: &[RoundedClip]) -> bool {
        let mut pool = self.clips.borrow_mut();
        // SAFETY: plain calls on the live visuals, on their thread.
        unsafe {
            let grow = pool.len() < clips.len() && !self.clips_failed.get();
            while pool.len() < clips.len() && !self.clips_failed.get() {
                let visual = self._composition.device.CreateVisual();
                let clip = self._composition.device.CreateRectangleClip();
                let (Ok(visual), Ok(clip)) = (visual, clip) else {
                    log::warn!("compose: no ancestor clip visual for a portal");
                    self.clips_failed.set(true);
                    break;
                };
                if visual.SetClip(&clip).is_err() {
                    if !self.clips_failed.replace(true) {
                        log::warn!("compose: no ancestor clip visual for a portal");
                    }
                    break;
                }
                pool.push((visual, clip));
            }
            if grow && !pool.is_empty() {
                // Rehangs the chain outer -> clips... -> inner (the inner's
                // content and tree below it are untouched by the move).
                if let Err(err) = self.outer.RemoveAllVisuals() {
                    log::warn!("compose: cannot rehang a portal's clips: {err}");
                }
                let mut parent = self.outer.clone();
                for (visual, _) in pool.iter() {
                    if let Err(err) = parent.AddVisual(visual, true, None) {
                        log::warn!("compose: cannot rehang a portal's clips: {err}");
                        break;
                    }
                    parent = visual.clone();
                }
                if (parent.as_raw() == self.outer.as_raw()
                    || pool
                        .last()
                        .is_some_and(|(v, _)| parent.as_raw() == v.as_raw()))
                    && let Err(err) = parent.AddVisual(&self.inner, true, None)
                {
                    log::warn!("compose: cannot rehang a portal's clips: {err}");
                }
            }
            for (i, (_, clip)) in pool.iter().enumerate() {
                let (rect, radii) = match clips.get(i) {
                    Some(c) => (&c.rect, c.radii),
                    // Disabled: clipped to a rectangle far past the window.
                    None => (
                        &D2D_RECT_F {
                            left: -1.0e7,
                            top: -1.0e7,
                            right: 1.0e7,
                            bottom: 1.0e7,
                        },
                        [0.0; 4],
                    ),
                };
                Self::set_clip(clip, rect, radii);
            }
            pool.len() >= clips.len()
        }
    }

    /// The web view was not drawn: its visual is out of the tree until it
    /// is drawn again (the next arrangement leaves it out).
    pub(crate) fn hidden(&self) {
        *self.applied.borrow_mut() = None;
    }
}

/// The intersection of two rectangles (empty ones have `right <= left`).
pub(crate) fn intersect(a: D2D_RECT_F, b: D2D_RECT_F) -> D2D_RECT_F {
    D2D_RECT_F {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    }
}

/// True when `r` covers no pixel.
pub(crate) fn is_empty(r: &D2D_RECT_F) -> bool {
    r.right <= r.left || r.bottom <= r.top
}

/// The bounds of `r` mapped by `m`.
pub(crate) fn map_bounds(m: &Matrix3x2, r: &D2D_RECT_F) -> D2D_RECT_F {
    let corners = [
        (r.left, r.top),
        (r.right, r.top),
        (r.right, r.bottom),
        (r.left, r.bottom),
    ];
    let mut out = D2D_RECT_F {
        left: f32::MAX,
        top: f32::MAX,
        right: f32::MIN,
        bottom: f32::MIN,
    };
    for (x, y) in corners {
        let px = x * m.M11 + y * m.M21 + m.M31;
        let py = x * m.M12 + y * m.M22 + m.M32;
        out.left = out.left.min(px);
        out.top = out.top.min(py);
        out.right = out.right.max(px);
        out.bottom = out.bottom.max(py);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
        D2D_RECT_F {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn maps_and_intersects_rects() {
        let m = Matrix3x2 {
            M11: 0.0,
            M12: 1.0,
            M21: -1.0,
            M22: 0.0,
            M31: 10.0,
            M32: 0.0,
        };
        // A quarter turn, then 10 to the right.
        assert_eq!(
            map_bounds(&m, &r(0.0, 0.0, 4.0, 2.0)),
            r(8.0, 0.0, 10.0, 4.0)
        );
        assert_eq!(
            intersect(r(0.0, 0.0, 10.0, 10.0), r(5.0, 5.0, 20.0, 20.0)),
            r(5.0, 5.0, 10.0, 10.0)
        );
        assert!(is_empty(&intersect(
            r(0.0, 0.0, 10.0, 10.0),
            r(10.0, 0.0, 20.0, 10.0)
        )));
    }

    /// A see-through window's composition, and its window.
    fn see_through() -> (Rc<crate::app::AppView>, Rc<Composition>) {
        let app = crate::app::AppView::new(
            None,
            crate::app::AppOptions {
                size: (200, 120),
                transparent: true,
                skip_taskbar: true,
                ..Default::default()
            },
        )
        .unwrap();
        let c = app
            .surface()
            .base
            .borrow()
            .clone()
            .expect("a see-through window's composition");
        (app, c)
    }

    /// Where a frame drew a 100 by 50 pixel card with rounded corners.
    fn card() -> Placement {
        Placement {
            matrix: Matrix3x2::translation(10.0, 10.0),
            size: (100, 50),
            clip: r(0.0, 0.0, 200.0, 120.0),
            radii: [8.0; 4],
            continuous: false,
            alpha: 1.0,
        }
    }

    /// A device of the test's own, to try the window's slots with.
    fn other_device() -> IDCompositionDesktopDevice {
        // SAFETY: a plain call.
        unsafe { DCompositionCreateDevice2(None) }.unwrap()
    }

    /// With the first backdrop view the target moves above the window's
    /// child windows and the blur takes the slot below them; after the
    /// last the target moves back down and the slot above is free again.
    #[test]
    fn backdrops_move_the_target_up_and_back() {
        if !crate::backdrop::supported() {
            return;
        }
        let (app, c) = see_through();
        let hwnd = app.hwnd();
        assert!(!c.topmost());
        c.backdrops_placed(&[card()]);
        assert!(c.topmost());
        assert!(c.has_backdrops());
        // Change only the curve, then move the same clip and switch back.
        let smooth = Placement {
            continuous: true,
            ..card()
        };
        c.backdrops_placed(std::slice::from_ref(&smooth));
        assert!(c.has_backdrops());
        c.backdrops_placed(&[Placement {
            matrix: Matrix3x2::translation(20.0, 10.0),
            ..smooth
        }]);
        assert!(c.has_backdrops());
        c.backdrops_placed(&[card()]);
        assert!(c.has_backdrops());
        let other = other_device();
        // SAFETY: plain calls on the test's own device and window.
        unsafe {
            assert!(other.CreateTargetForHwnd(hwnd, true).is_err());
            assert!(other.CreateTargetForHwnd(hwnd, false).is_err());
        }
        c.backdrops_placed(&[]);
        assert!(!c.topmost());
        assert!(!c.has_backdrops());
        // SAFETY: as above.
        unsafe {
            assert!(other.CreateTargetForHwnd(hwnd, true).is_ok());
            assert!(other.CreateTargetForHwnd(hwnd, false).is_err());
        }
        app.stop();
        // SAFETY: the test's own window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd) };
    }

    /// A window whose slot above its child windows is taken shows no blur
    /// and keeps its target below them, and does not try again once the
    /// slot is free.
    #[test]
    fn a_backdrop_that_cannot_be_made_is_not_tried_again() {
        if !crate::backdrop::supported() {
            return;
        }
        let (app, c) = see_through();
        let hwnd = app.hwnd();
        let other = other_device();
        // SAFETY: a plain call on the test's own device and window.
        let taken = unsafe { other.CreateTargetForHwnd(hwnd, true) }.unwrap();
        c.backdrops_placed(&[card()]);
        assert!(!c.topmost());
        assert!(!c.has_backdrops());
        drop(taken);
        c.backdrops_placed(&[card()]);
        assert!(!c.topmost());
        assert!(!c.has_backdrops());
        app.stop();
        // SAFETY: the test's own window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd) };
    }

    /// A blur that can no longer be placed is dropped and the target moves
    /// back below the child windows.
    #[test]
    fn a_backdrop_that_cannot_be_placed_is_given_up() {
        if !crate::backdrop::supported() {
            return;
        }
        let (app, c) = see_through();
        c.backdrops_placed(&[card()]);
        assert!(c.has_backdrops());
        crate::backdrop::close_compositor();
        let moved = Placement {
            matrix: Matrix3x2::translation(20.0, 10.0),
            ..card()
        };
        c.backdrops_placed(&[moved]);
        assert!(!c.has_backdrops());
        assert!(!c.topmost());
        c.backdrops_placed(&[card()]);
        assert!(!c.has_backdrops());
        assert!(!c.topmost());
        app.stop();
        // SAFETY: the test's own window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    /// The last view of a thread closes with its blur showing: the thread's
    /// compositor goes with it, and a view opened later shows blurs again.
    #[test]
    fn closing_the_last_view_releases_the_compositor() {
        if !crate::backdrop::supported() {
            return;
        }
        std::thread::spawn(|| {
            for _ in 0..2 {
                let (app, c) = see_through();
                c.backdrops_placed(&[card()]);
                assert!(c.has_backdrops());
                assert!(crate::backdrop::is_cached());
                let hwnd = app.hwnd();
                drop(c);
                app.stop();
                drop(app);
                // SAFETY: the test's own window.
                let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd) };
                assert!(!crate::backdrop::is_cached());
            }
        })
        .join()
        .expect("isolated backdrop thread panicked");
    }

    #[test]
    fn places_bounds_at_the_translation() {
        let p = Placement {
            matrix: Matrix3x2::translation(10.4, 20.6),
            size: (100, 50),
            clip: r(0.0, 0.0, 1.0, 1.0),
            radii: [0.0; 4],
            continuous: false,
            alpha: 1.0,
        };
        let b = p.bounds();
        assert_eq!((b.left, b.top, b.right, b.bottom), (10, 21, 110, 71));
    }

    /// A portal hangs one clipped visual per rounded clipping ancestor
    /// between its outer and inner visuals, made as placements first need
    /// them.
    #[test]
    fn a_portal_clips_to_its_rounded_ancestors() {
        let (app, c) = see_through();
        let portal = Portal::new(c.clone()).unwrap();
        let clip = |left: f32| RoundedClip {
            rect: r(left, 0.0, left + 100.0, 50.0),
            radii: [6.0; 4],
        };
        let at = card();
        portal.place(&at, &[clip(0.0), clip(10.0)]);
        assert_eq!(portal.clips.borrow().len(), 2);
        // Fewer ancestors than the pool: the extra visuals stay, disabled.
        portal.place(&at, &[clip(20.0)]);
        assert_eq!(portal.clips.borrow().len(), 2);
        // More ancestors than before: the pool grows.
        let three = [clip(0.0), clip(10.0), clip(20.0)];
        portal.place(&at, &three);
        assert_eq!(portal.clips.borrow().len(), 3);
        let applied = portal.applied.borrow();
        let (placed, clips) = applied.as_ref().expect("place recorded");
        assert_eq!(*placed, at);
        assert_eq!(clips.as_ref(), three.as_slice());
        drop(applied);
        portal.hidden();

        let nested = Composition::new_nested(&c, portal.target()).unwrap();
        assert!(nested.nested());
        assert!(!c.nested());
        nested.detach();
        app.stop();
        // SAFETY: the test's own window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    /// A frame of `c`'s window (`hwnd`) that draws `used` layers (nothing in
    /// them) above as many web views, as the renderer does: whether the
    /// window presents.
    fn frame(gfx: &Gfx, c: &Composition, hwnd: HWND, used: usize) -> bool {
        for index in 0..used {
            c.prepare_layer(gfx, index, (64, 64)).unwrap();
            drop(c.begin_layer(gfx, index, 1.0).unwrap());
        }
        c.end_layer(gfx).unwrap();
        let window_now = c.layers_drawn(used, hwnd);
        let above: Vec<usize> = (1..=used).collect();
        c.arrange(&vec![None; used], &above);
        window_now
    }

    /// Waits on the thread's flag alone, for the change under way to be
    /// composed: a frame of the window's own would arrange its tree too.
    fn composed(c: &Composition) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while c
            .change
            .borrow()
            .as_ref()
            .is_some_and(|change| !change.composed.load(Ordering::Acquire))
        {
            assert!(std::time::Instant::now() < deadline, "never composed");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// A frame that changes the number of layers shows in one `Commit` when
    /// only layers change. When the first come, the window's swap chain
    /// presents once they show, in a second step that draws nothing; when
    /// the last go, their visuals stay at the bottom until then.
    #[test]
    fn a_change_of_the_layers_shows_in_two_steps_only_with_the_window() {
        let Ok(gfx) = crate::gfx::get() else {
            return;
        };
        let (app, c) = see_through();
        let hwnd = app.hwnd();
        let raw = |v: &IDCompositionVisual2| v.as_raw();
        let visual = |index: usize| c.layers.borrow()[index].visual.clone();
        let order = || c.order.borrow().iter().map(raw).collect::<Vec<_>>();
        let frame = |used| frame(&gfx, &c, hwnd, used);

        assert!(!frame(1), "the window waits for the first layer");
        assert_eq!(order(), [raw(&visual(0))]);
        composed(&c);
        assert_eq!(c.finish_change(), Some(true), "then it presents");
        assert!(c.change.borrow().is_none());
        assert_eq!(c.finish_change(), None, "once");

        let first = visual(0);
        assert!(frame(2));
        assert!(c.change.borrow().is_none(), "layers alone: one step");
        assert_eq!(order(), [raw(&first), raw(&visual(1))]);
        assert_eq!(
            c.layer_state_for_test(0),
            Some((true, Some(1))),
            "the layer keeps its surface"
        );
        assert!(frame(1));
        assert!(c.change.borrow().is_none());
        assert_eq!(order(), [raw(&first)]);

        assert!(frame(0), "the window takes the layer's part at once");
        assert_eq!(order(), [raw(&first)], "the layer stays until then");
        composed(&c);
        assert_eq!(c.finish_change(), Some(false), "nothing to present");
        assert!(order().is_empty());
        assert!(c.change.borrow().is_none());
        app.stop();
        // SAFETY: the test's own window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    /// A change that comes while another waits for its composition starts
    /// from the tree as it is: the window still waits for its first layers,
    /// and what the change before keeps stays until this one is composed,
    /// but for the layers that show again. A frame drawn meanwhile takes the
    /// second step's place.
    #[test]
    fn changes_back_to_back_show_in_two_steps_too() {
        let Ok(gfx) = crate::gfx::get() else {
            return;
        };
        let (app, c) = see_through();
        let hwnd = app.hwnd();
        let raw = |v: &IDCompositionVisual2| v.as_raw();
        let visual = |index: usize| c.layers.borrow()[index].visual.clone();
        let order = || c.order.borrow().iter().map(raw).collect::<Vec<_>>();
        let frame = |used| frame(&gfx, &c, hwnd, used);
        let once_each = || {
            let mut seen = order();
            let all = seen.len();
            seen.sort();
            seen.dedup();
            seen.len() == all
        };

        // 0 → 1, and 1 → 2 while it waits: the window waits on.
        assert!(!frame(1));
        assert!(!frame(2), "the window still waits for its first layers");
        assert!(!frame(2), "a frame drawn meanwhile waits too");
        composed(&c);
        assert!(frame(2), "the frame after it is the second step");
        assert!(c.change.borrow().is_none());
        assert_eq!(order(), [raw(&visual(0)), raw(&visual(1))]);

        // 2 → 0, and 0 → 1 before that was composed: layer 0 shows again,
        // layer 1 stays kept, and the window waits for layer 0.
        let (zero, one) = (visual(0), visual(1));
        assert!(frame(0));
        assert_eq!(order(), [raw(&zero), raw(&one)]);
        assert!(!frame(1));
        assert!(once_each(), "no visual twice: {:?}", order());
        assert_eq!(order(), [raw(&one), raw(&zero)], "kept below, layer above");
        composed(&c);
        assert_eq!(c.finish_change(), Some(true));
        assert_eq!(order(), [raw(&zero)]);

        // 1 → 0 settles: its second step changes nothing more.
        assert!(frame(0));
        composed(&c);
        assert!(frame(0));
        assert!(c.change.borrow().is_none(), "no change after it");
        assert!(order().is_empty());
        app.stop();
        // SAFETY: the test's own window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    /// The window's frames take a layer from one to none: the first step
    /// keeps it at the bottom of the tree, and the frame of the second,
    /// which composes nothing any more, takes it out.
    #[test]
    fn the_last_layer_leaves_the_tree_through_the_frames() {
        use nsh_core::{Color, ViewKind};
        use windows::Win32::{
            Graphics::Dwm::DwmFlush,
            UI::WindowsAndMessaging::{
                DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, SW_SHOWNOACTIVATE,
                ShowWindow, TranslateMessage,
            },
        };

        use crate::view::{Hosted, Native, NshView};

        /// A composed item: a visual of its own, nothing drawn.
        struct Composed(IDCompositionVisual2);
        impl Hosted for Composed {
            fn draw(&self, _cx: &mut crate::render::DrawCx<'_>, _size: (f32, f32)) {}
            fn composed(&self) -> bool {
                true
            }
            fn visual(&self) -> Option<IDCompositionVisual2> {
                Some(self.0.clone())
            }
        }

        if crate::gfx::get().is_err() {
            return;
        }
        let app = crate::app::AppView::new(
            None,
            crate::app::AppOptions {
                size: (320, 200),
                skip_taskbar: true,
                ..Default::default()
            },
        )
        .unwrap();
        // Shown: the window paints the second step it asks for.
        // SAFETY: the test's own window, shown without the focus.
        let _ = unsafe { ShowWindow(app.hwnd(), SW_SHOWNOACTIVATE) };
        let surface = app.surface().clone();
        let c = surface.compose().unwrap();
        let (width, height) = surface.pixel_size();
        let scale = surface.scale();
        let (w, h) = (width as f32 / scale, height as f32 / scale);
        surface.root.state_mut().frame = crate::geom::rect(0.0, 0.0, w, h);
        let view = |id: u32, color: Option<Color>| {
            let view = NshView::new(id, ViewKind::View);
            let mut state = view.state_mut();
            state.frame = crate::geom::rect(0.0, 0.0, w, h);
            if let Some(color) = color {
                state.style.background_color = color;
            }
            drop(state);
            view
        };
        let content = view(11, Some(Color::rgba(37, 99, 235, 160)));
        content.insert_before(&surface.root, None);
        let item = view(20, None);
        // SAFETY: a visual on the window's own composition device.
        let visual = unsafe { c.device().CreateVisual() }.unwrap();
        item.state_mut().natives.push(Native {
            item: Rc::new(Composed(visual)) as Rc<dyn Hosted>,
            rect: crate::geom::rect(0.0, 0.0, w / 2.0, h / 2.0),
        });
        // Runs the window's frames, the ones it asks for, until `done`.
        let settle = |done: &dyn Fn() -> bool, what: &str| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            loop {
                // SAFETY: a plain call; it returns after DWM's next
                // composition.
                let _ = unsafe { DwmFlush() };
                let mut msg = MSG::default();
                // SAFETY: dispatching messages of this thread's queue.
                unsafe {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
                if done() {
                    return;
                }
                assert!(std::time::Instant::now() < deadline, "{what}");
            }
        };
        let over = || c.change.borrow().is_none();

        // The item goes below the content, which goes into a layer.
        item.insert_before(&surface.root, Some(&content));
        surface.paint();
        settle(&|| over() && c.active.get() == 1, "one layer shown");
        assert!(c.holds_arranged());
        // The item goes: the layer is kept until that was composed, and
        // the frame after composes nothing.
        item.unparent();
        surface.paint();
        settle(&over, "the change composed");
        settle(&|| c.arranged_count() == 0, "the layer taken out");
        assert!(!c.holds_arranged());
        app.stop();
        drop(c);
        // SAFETY: the test's own window.
        let _ = unsafe { DestroyWindow(app.hwnd()) };
    }

    #[test]
    fn release_surfaces_drops_the_layer_surfaces_and_restores() {
        let Ok(gfx) = crate::gfx::get() else {
            return;
        };
        let (app, c) = see_through();
        let hwnd = app.hwnd();
        frame(&gfx, &c, hwnd, 1);
        assert_eq!(c.layer_state_for_test(0), Some((true, Some(1))));
        // The next frame makes a fresh surface and shows it (`SetContent`).
        c.release_surfaces();
        assert_eq!(c.layer_state_for_test(0), Some((false, None)));
        frame(&gfx, &c, hwnd, 1);
        assert_eq!(c.layer_state_for_test(0), Some((true, Some(2))));
        // So does a device loss, with a new surface factory.
        c.device_lost();
        assert!(c.factory.borrow().is_none());
        frame(&gfx, &c, hwnd, 1);
        assert_eq!(c.layer_state_for_test(0), Some((true, Some(3))));
        app.stop();
        // SAFETY: the test's own window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    /// Releasing the last hosted item queues a whole frame that takes
    /// the arranged layers out of a kept (`base`) tree: until that
    /// frame draws they stay (no blank frame), after it they are gone
    /// (a frame without a composition never arranges).
    #[test]
    fn closing_the_last_host_takes_layers_out_of_a_kept_tree() {
        struct StubItem(IDCompositionVisual2);

        impl crate::view::Hosted for StubItem {
            fn draw(&self, _cx: &mut crate::render::DrawCx<'_>, _size: (f32, f32)) {}
            fn composed(&self) -> bool {
                true
            }
            fn visual(&self) -> Option<IDCompositionVisual2> {
                Some(self.0.clone())
            }
        }

        let (app, c) = see_through();
        let surface = app.surface();
        surface.compose().expect("the base is picked up");
        // SAFETY: a visual on the test's own device.
        let visual = unsafe { c.device().CreateVisual() }.unwrap();
        let view = crate::view::NshView::new(9, nsh_core::ViewKind::View);
        view.insert_before(&surface.root, None);
        {
            let mut s = view.state_mut();
            s.frame = crate::geom::rect(10.0, 10.0, 100.0, 50.0);
            s.natives.push(crate::view::Native {
                item: Rc::new(StubItem(visual)) as Rc<dyn crate::view::Hosted>,
                rect: crate::geom::rect(10.0, 10.0, 100.0, 50.0),
            });
        }
        surface.root.state_mut().frame = crate::geom::rect(0.0, 0.0, 200.0, 120.0);
        surface.paint();
        let arranged = c.order.borrow().len();
        assert!(arranged >= 1, "the item's visual is arranged");
        view.state_mut().natives.clear();
        let _ = surface.take_damage();
        assert!(!surface.has_damage());
        surface.note_host_closed();
        assert!(surface.composition().is_none());
        assert_eq!(
            c.order.borrow().len(),
            arranged,
            "layers stay until the next frame takes them out"
        );
        assert!(surface.has_damage(), "a whole frame is queued");
        // The hidden window's frame can sit in target/present retry
        // after the release; pump so its retry timer fires.
        assert!(
            surface.paint_until(|| c.order.borrow().is_empty()),
            "the next frame took them out"
        );
        app.stop();
        // SAFETY: the test's own window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }
}
