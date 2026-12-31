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
//! with the `Commit` that arranges the tree, at once with it. The window's
//! own swap chain presents its part of the frame right after that `Commit`
//! in a frame with layers, and right before it in one without (the last
//! ones going), so when the first layers come or the last go, and part of
//! its picture moves into them or out of them, both reach DWM for the same
//! composition. With layers, the `Commit` submits the device's work, the
//! swap chain's drawing with the layers', and the `Present` after it has
//! none left to submit; without, the window's part comes back before the
//! layers go.
//!
//! A layer a frame does not draw into keeps its texture: an update of its
//! whole surface is begun and suspended (`BeginDraw`, `SuspendDraw`), and
//! the frame that needs the layer again resumes it (`ResumeDraw`) instead
//! of beginning one. A surface no update holds gives its texture back a
//! couple of `Commit`s later, and the next frame that drew into it would
//! wait for a new one, its pages touched for the first time as it is
//! cleared. The update is begun by the second frame without the layer,
//! before its `Commit`: in the first, DWM may still show the texture until
//! it composes the `Commit` that takes the layer out, and an update begun
//! then is given another one. Only one update is drawn into at a time
//! on a device, so a suspended one is ended (`ResumeDraw`, `EndDraw`) only
//! while none is open: at the start of a frame for the surfaces it makes
//! again at another size or on another device, when the surfaces are
//! released, after a device loss, and when the composition goes. Ended so,
//! a surface is never shown again (it is dropped).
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
};

use windows::{
    Win32::{
        Foundation::{HWND, POINT},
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
            Dxgi::{
                Common::{
                    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
                },
                CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_SCALING_STRETCH,
                DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIFactory2, IDXGISurface, IDXGISwapChain1,
            },
        },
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
    /// The root's visuals as last arranged, bottom to top.
    order: RefCell<Vec<IDCompositionVisual2>>,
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
    /// How many draws into a layer resumed an update suspended in its
    /// surface ([`Composition::resumed_for_test`]).
    #[cfg(test)]
    resumed: Cell<u32>,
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
    /// An update of the whole of `surface` begun and suspended while the
    /// layer is not drawn into ([`Composition::suspend_idle`]).
    suspended: Option<Suspended>,
    /// Frames the layer has been out of the tree for, counted up to 1, with
    /// no update suspended in it: the second suspends one before its
    /// `Commit` ([`Composition::suspend_idle`]).
    idle_frames: u8,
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

/// An update of a layer's whole surface begun and suspended
/// ([`Composition::suspend_idle`]): the texture DirectComposition gave for
/// it, and where the surface lies in it.
struct Suspended {
    texture: IDXGISurface,
    at: POINT,
}

impl Layer {
    /// Ends the update suspended in its surface, if one is: no other update
    /// may be open on the device. What it holds was never drawn: the surface
    /// is dropped or made again next, never shown so.
    fn close_suspended(&mut self) {
        let Some(Suspended { texture, .. }) = self.suspended.take() else {
            return;
        };
        drop(texture);
        if let Some(surface) = &self.surface {
            // SAFETY: plain calls on a live surface whose update was
            // suspended, no other being drawn into; failures leave nothing
            // to undo, as the surface goes.
            unsafe {
                let _ = surface.ResumeDraw();
                let _ = surface.EndDraw();
            }
        }
    }

    /// Drops its surface, the update suspended in it ended first (no other
    /// may be open on the device): whether it had one.
    fn release(&mut self) -> bool {
        self.close_suspended();
        self.idle_frames = 0;
        let had = self.surface.take().is_some();
        if had {
            // SAFETY: a plain call on a live visual.
            let _ = unsafe { self.visual.SetContent(None) };
        }
        had
    }
}

impl Open {
    /// Ends the draw into the layer without copying what the bitmap holds
    /// (the pass is cut short: a device loss, the surfaces released).
    fn close(self) {
        drop(self.target);
        drop(self.copy);
        // SAFETY: closes the draw `begin_layer` began.
        let _ = unsafe { self.surface.EndDraw() };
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
            resumed: Cell::new(0),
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
        let size = (size.0.max(1), size.1.max(1));
        let generation = gfx::generation();
        let mut layers = self.layers.borrow_mut();
        // The frame's first layer, no update open: the surfaces of another
        // size or device go now, the updates suspended in them ended while
        // that is allowed. Those the frame draws into are made again below.
        if self.open.borrow().is_none() {
            for layer in layers
                .iter_mut()
                .filter(|l| (l.size, l.generation) != (size, generation))
            {
                layer.release();
            }
        }
        while layers.len() <= index {
            // SAFETY: a plain call on the live device.
            let visual = unsafe { self.device.CreateVisual()? };
            layers.push(Layer {
                visual,
                surface: None,
                size: (0, 0),
                generation: 0,
                suspended: None,
                idle_frames: 0,
                #[cfg(test)]
                surface_allocs: 0,
            });
        }
        let layer = &mut layers[index];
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
        // An update still suspended in the surface replaced (a layer is drawn
        // into, so it cannot be ended): its texture dropped, then the surface.
        layer.suspended = None;
        layer.idle_frames = 0;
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
    /// ended. An update suspended in the layer's surface while it was not
    /// drawn into is resumed ([`Composition::suspend_idle`]).
    pub(crate) fn begin_layer(&self, gfx: &Gfx, index: usize, scale: f32) -> Result<ID2D1Bitmap1> {
        self.end_layer(gfx)?;
        let (surface, size, suspended) = {
            let mut layers = self.layers.borrow_mut();
            match layers.get_mut(index) {
                Some(Layer {
                    surface: Some(surface),
                    size,
                    suspended,
                    ..
                }) => (surface.clone(), *size, suspended.take()),
                _ => {
                    return Err(windows::core::Error::from_hresult(
                        windows::Win32::Foundation::E_UNEXPECTED,
                    ));
                }
            }
        };
        let (texture, at) = match suspended {
            Some(Suspended { texture, at }) => {
                // SAFETY: a plain call on a live surface of this device whose
                // update of all of it was suspended, no other being drawn into
                // (ended above); `EndDraw` follows below or in `end_layer`.
                if let Err(err) = unsafe { surface.ResumeDraw() } {
                    drop(texture);
                    // SAFETY: ends the update suspended (an implied resume).
                    let _ = unsafe { surface.EndDraw() };
                    return Err(err);
                }
                #[cfg(test)]
                self.resumed.set(self.resumed.get() + 1);
                (texture, at)
            }
            None => {
                let mut at = POINT::default();
                // SAFETY: a plain call on a live surface of this device, no
                // other being drawn into (ended above); `EndDraw` follows below
                // or in `end_layer`.
                let texture: IDXGISurface = unsafe { surface.BeginDraw(None, &mut at)? };
                (texture, at)
            }
        };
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
                drop(texture);
                // SAFETY: closes the draw begun or resumed above.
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
        if open.copy.is_none() {
            self.read_back(gfx, &open);
        }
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
        #[cfg(test)]
        if let Some((texture, at)) = &open.copy {
            self.read_texture(gfx, &open, texture, *at);
        }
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

    /// Monotonic identifier unique to this DirectComposition instance.
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    /// Stacks the web views' visuals (bottom to top) with the layers drawn
    /// this frame: `layers[i]` is how many web views are below layer `i`.
    /// Entries that are `None` (an item not yet bound to this window) keep
    /// their index for layer ordering without inserting a foreign visual.
    /// Keeps the textures of the layers it did not draw into
    /// ([`Composition::suspend_idle`]), then commits the frame's changes (the
    /// visuals' placements too).
    pub(crate) fn arrange(&self, portals: &[Option<IDCompositionVisual2>], layers: &[usize]) {
        let order: Vec<IDCompositionVisual2> = {
            let made = self.layers.borrow();
            let mut out = Vec::with_capacity(portals.len() + layers.len());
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
            self.suspend_idle(layers.len());
            if let Err(err) = self.device.Commit() {
                log::warn!("compose: commit failed: {err}");
            }
        }
    }

    /// Before the frame's `Commit`, begins an update of the whole surface of
    /// each layer past the first `used` (not in the tree that `Commit` shows)
    /// that holds none, and suspends it: the surface keeps its texture while
    /// the layer is not drawn into, and [`Composition::begin_layer`] resumes
    /// the update when it is again. Not in the first frame without the
    /// layer but in the second: until DWM has composed the `Commit` that
    /// takes the layer out, its texture may still be on screen, and an
    /// update begun then is given another (one more of the window's size,
    /// its pages touched for the first time). A surface that holds no update
    /// gives its texture back from its second `Commit` without the layer on,
    /// the second frame's, so the update is suspended before that one. Only
    /// while no draw into a layer is open, as one update at a time is drawn
    /// into on a device.
    fn suspend_idle(&self, used: usize) {
        if self.open.borrow().is_some() {
            return;
        }
        for (i, layer) in self.layers.borrow_mut().iter_mut().enumerate() {
            if i < used {
                layer.idle_frames = 0;
                continue;
            }
            let Some(surface) = &layer.surface else {
                continue;
            };
            if layer.suspended.is_some() {
                continue;
            }
            if layer.idle_frames == 0 {
                layer.idle_frames = 1;
                continue;
            }
            let mut at = POINT::default();
            // SAFETY: plain calls on a live surface of this device with no
            // update open on it: none of this composition's (checked above;
            // each one begun here is suspended or ended before the next), and
            // none of another tree on the device, which draws in a pass of
            // its own.
            unsafe {
                let texture: IDXGISurface = match surface.BeginDraw(None, &mut at) {
                    Ok(texture) => texture,
                    Err(err) => {
                        log::debug!("compose: an idle layer's texture not kept: {err}");
                        continue;
                    }
                };
                if let Err(err) = surface.SuspendDraw() {
                    log::debug!("compose: an idle layer's texture not kept: {err}");
                    drop(texture);
                    let _ = surface.EndDraw();
                    continue;
                }
                layer.suspended = Some(Suspended { texture, at });
            }
        }
    }

    /// Whether its tree holds what [`Composition::arrange`] put there: a
    /// frame that composes nothing, after one that composed nothing either,
    /// still arranges it then, so that none of it stays.
    pub(crate) fn holds_arranged(&self) -> bool {
        !self.order.borrow().is_empty()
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

    /// Shows the whole tree `(x, y)` pixels from the window's corner.
    pub(crate) fn shift(&self, (x, y): (i32, i32)) -> Result<()> {
        // SAFETY: plain calls on this composition's live visuals.
        unsafe {
            self.root.SetOffsetX2(x as f32)?;
            self.root.SetOffsetY2(y as f32)?;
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
        // The draw left open ends first: then those suspended can.
        if let Some(open) = self.open.borrow_mut().take() {
            open.close();
        }
        self.factory.borrow_mut().take();
        self.scratch.borrow_mut().take();
        for layer in self.layers.borrow_mut().iter_mut() {
            layer.release();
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
        // A draw left open ends first: then those suspended can.
        if let Some(open) = self.open.borrow_mut().take() {
            open.close();
        }
        self.scratch.borrow_mut().take();
        for layer in self.layers.borrow_mut().iter_mut() {
            changed |= layer.release();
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

    /// Whether layer `index`'s surface holds an update suspended while the
    /// layer is not drawn into ([`Composition::suspend_idle`]).
    #[cfg(test)]
    pub(crate) fn suspended_for_test(&self, index: usize) -> bool {
        self.layers
            .borrow()
            .get(index)
            .is_some_and(|l| l.suspended.is_some())
    }

    /// Layer `index`'s surface.
    #[cfg(test)]
    pub(crate) fn layer_surface_for_test(&self, index: usize) -> Option<IDCompositionSurface> {
        self.layers.borrow().get(index)?.surface.clone()
    }

    /// How many draws into a layer resumed the update suspended in its
    /// surface ([`Composition::begin_layer`]).
    #[cfg(test)]
    pub(crate) fn resumed_for_test(&self) -> u32 {
        self.resumed.get()
    }

    /// Keeps the pixels of each layer from now on, as the pass leaves them,
    /// for [`Composition::layer_pixels_for_test`]; with `copied`, drawn into
    /// the scratch bitmap whatever texture the surface is in.
    #[cfg(test)]
    pub(crate) fn read_layers_for_test(&self, copied: bool) {
        self.always_copied.set(copied);
        *self.drawn.borrow_mut() = Some(Vec::new());
    }

    /// The pixels of layer `index` when it was drawn last (BGRA,
    /// premultiplied), and their width ([`Composition::read_layers_for_test`]):
    /// all of the bitmap it was drawn into when that was the surface's
    /// texture (which may be larger than the layer), else the layer's place
    /// in the texture, once copied there.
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

    /// Records what the copy of `open`'s bitmap put into `texture`, at `at`,
    /// when asked to.
    #[cfg(test)]
    fn read_texture(&self, gfx: &Gfx, open: &Open, texture: &ID3D11Resource, at: POINT) {
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC,
            D3D11_USAGE_STAGING,
        };

        let mut drawn = self.drawn.borrow_mut();
        let Some(drawn) = drawn.as_mut() else {
            return;
        };
        let (w, h) = open.size;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        // SAFETY: COM calls on live objects of this thread: the box lies in
        // the texture (the surface's place in it), the copy has the same
        // format, and the mapped rows are read within its pitch and height,
        // unmapped before returning.
        let pixels = unsafe {
            (|| -> Result<LayerPixels> {
                let mut read = None;
                gfx.d3d.CreateTexture2D(&desc, None, Some(&mut read))?;
                let read = read.ok_or_else(|| {
                    windows::core::Error::from_hresult(windows::Win32::Foundation::E_UNEXPECTED)
                })?;
                let context = gfx.d3d.GetImmediateContext()?;
                let area = D3D11_BOX {
                    left: at.x as u32,
                    top: at.y as u32,
                    front: 0,
                    right: at.x as u32 + w,
                    bottom: at.y as u32 + h,
                    back: 1,
                };
                context.CopySubresourceRegion(&read, 0, 0, 0, 0, texture, 0, Some(&area));
                let mut map = D3D11_MAPPED_SUBRESOURCE::default();
                context.Map(&read, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
                let mut out = Vec::with_capacity((w * h * 4) as usize);
                for row in 0..h as usize {
                    let start = (map.pData as *const u8).add(row * map.RowPitch as usize);
                    out.extend_from_slice(std::slice::from_raw_parts(start, w as usize * 4));
                }
                context.Unmap(&read, 0);
                Ok((out, w))
            })()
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

impl Drop for Composition {
    /// The updates its layers' surfaces hold end with it: a draw left open
    /// first, then those suspended.
    fn drop(&mut self) {
        if let Some(open) = self.open.get_mut().take() {
            open.close();
        }
        for layer in self.layers.get_mut() {
            layer.close_suspended();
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

    /// A frame of `c`'s window that draws `used` layers (nothing in them)
    /// above as many web views, as the renderer does.
    fn frame(gfx: &Gfx, c: &Composition, used: usize) {
        draw(gfx, c, (64, 64), &vec![None; used]);
    }

    /// A frame that draws a layer of `size` pixels above a web view for
    /// each of `colors`, all of it that color (`None`: nothing drawn), and
    /// arranges the tree, as the renderer does.
    fn draw(gfx: &Gfx, c: &Composition, size: (u32, u32), colors: &[Option<[u8; 3]>]) {
        for (index, color) in colors.iter().enumerate() {
            c.prepare_layer(gfx, index, size).unwrap();
            let target = c.begin_layer(gfx, index, 1.0).unwrap();
            if let Some(color) = color {
                fill(gfx, c, &target, *color);
            }
        }
        c.end_layer(gfx).unwrap();
        let above: Vec<usize> = (1..=colors.len()).collect();
        c.arrange(&vec![None; colors.len()], &above);
    }

    /// Fills the layer begun last, its bitmap `target`, with `color`: its
    /// pixels alone, as the renderer does ([`Composition::layer_clip`]).
    fn fill(gfx: &Gfx, c: &Composition, target: &ID2D1Bitmap1, [r, g, b]: [u8; 3]) {
        use windows::Win32::Graphics::Direct2D::{
            Common::D2D1_COLOR_F, D2D1_ANTIALIAS_MODE_ALIASED,
        };

        let clip = c.layer_clip();
        // SAFETY: COM calls on the live context and a bitmap of its device,
        // between its `BeginDraw` and `EndDraw`, the clip popped before; the
        // target unset after.
        unsafe {
            gfx.dc.SetTarget(target);
            gfx.dc.BeginDraw();
            gfx.dc.SetTransform(&Matrix3x2::identity());
            if let Some((w, h)) = clip {
                let rect = D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: w as f32,
                    bottom: h as f32,
                };
                gfx.dc
                    .PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_ALIASED);
            }
            gfx.dc.Clear(Some(&D2D1_COLOR_F {
                r: f32::from(r) / 255.0,
                g: f32::from(g) / 255.0,
                b: f32::from(b) / 255.0,
                a: 1.0,
            }));
            if clip.is_some() {
                gfx.dc.PopAxisAlignedClip();
            }
            gfx.dc.EndDraw(None, None).unwrap();
            gfx.dc.SetTarget(None);
        }
    }

    /// The color of layer `index` of `size` pixels as drawn last, when its
    /// corners and centre have the same.
    fn color_of(c: &Composition, index: usize, size: (u32, u32)) -> Option<[u8; 3]> {
        let (pixels, width) = c.layer_pixels_for_test(index)?;
        let at = |x: u32, y: u32| {
            let i = ((y * width + x) * 4) as usize;
            [pixels[i + 2], pixels[i + 1], pixels[i]]
        };
        let (w, h) = size;
        let seen = [
            at(0, 0),
            at(w - 1, 0),
            at(w / 2, h / 2),
            at(0, h - 1),
            at(w - 1, h - 1),
        ];
        seen.iter().all(|p| *p == seen[0]).then_some(seen[0])
    }

    /// Whether `surface` holds no update (`EndDraw` finds none to end).
    fn ended(surface: &IDCompositionSurface) -> bool {
        // SAFETY: a plain call on a live surface.
        let ended = unsafe { surface.EndDraw() };
        ended.is_err_and(|err| {
            err.code() == windows::Win32::Foundation::DCOMPOSITION_ERROR_SURFACE_NOT_BEING_RENDERED
        })
    }

    const RED: [u8; 3] = [220, 38, 38];
    const GREEN: [u8; 3] = [22, 163, 74];
    const BLUE: [u8; 3] = [37, 99, 235];

    /// A frame that changes how many layers there are shows with its one
    /// `Commit`, whatever it changes: the tree holds the layers it drew.
    #[test]
    fn a_change_of_the_layers_shows_with_its_frame() {
        let Ok(gfx) = crate::gfx::get() else {
            return;
        };
        let (app, c) = see_through();
        let raw = |v: &IDCompositionVisual2| v.as_raw();
        let visual = |index: usize| c.layers.borrow()[index].visual.clone();
        let order = || c.order.borrow().iter().map(raw).collect::<Vec<_>>();

        for used in [1, 2, 1, 0, 2, 0, 1] {
            frame(&gfx, &c, used);
            let layers: Vec<_> = (0..used).map(|i| raw(&visual(i))).collect();
            assert_eq!(order(), layers, "{used} layers");
            assert_eq!(c.holds_arranged(), used > 0);
        }
        assert_eq!(
            c.layer_state_for_test(0),
            Some((true, Some(1))),
            "the layer keeps its surface"
        );
        app.stop();
        // SAFETY: the test's own window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    /// A layer that is not drawn into keeps its texture: from the second
    /// frame without it (not the first, which takes it out of the tree), its
    /// surface holds an update, suspended, until a frame draws into the
    /// layer again and resumes it. At the size of a window (a texture of the
    /// surface's own) and a small one (a part of a texture other surfaces
    /// may share, drawn into while the update of another part is suspended),
    /// the layers show what each frame draws through
    /// 1 → 2 → 1 → 1 → 0 → 0 → 1 → 2 → 1 → 2.
    #[test]
    fn a_layer_not_drawn_into_keeps_its_texture_and_draws_again() {
        let Ok(gfx) = crate::gfx::get() else {
            return;
        };
        for size in [(1904, 1041), (240, 160)] {
            let (app, c) = see_through();
            c.read_layers_for_test(false);
            let raw = |v: &IDCompositionVisual2| v.as_raw();
            let order = || c.order.borrow().iter().map(raw).collect::<Vec<_>>();
            let mut resumed = 0;
            // The frames each layer has been out of the tree for.
            let mut out = [0; 2];
            for (frame, used) in [1, 2, 1, 1, 0, 0, 1, 2, 1, 2].into_iter().enumerate() {
                let colors: Vec<[u8; 3]> = (0..used)
                    .map(|i| [10 + 24 * frame as u8, 100 + 60 * i as u8, 30])
                    .collect();
                resumed += (0..used).filter(|&i| c.suspended_for_test(i)).count() as u32;
                draw(
                    &gfx,
                    &c,
                    size,
                    &colors.iter().copied().map(Some).collect::<Vec<_>>(),
                );
                let given = c.last_texture_for_test();
                for (i, color) in colors.iter().enumerate() {
                    assert_eq!(
                        color_of(&c, i, size),
                        Some(*color),
                        "{size:?}, frame {frame}, layer {i}: {given:?}"
                    );
                }
                assert_eq!(c.resumed_for_test(), resumed, "{size:?}, frame {frame}");
                for (i, out) in out.iter_mut().enumerate() {
                    *out = if i < used { 0 } else { *out + 1 };
                }
                let layers = c.layers.borrow();
                for (i, layer) in layers.iter().enumerate() {
                    assert_eq!(
                        layer.suspended.is_some(),
                        out[i] >= 2,
                        "{size:?}, frame {frame}, layer {i}: suspended from the second frame without it"
                    );
                    assert_eq!(layer.surface_allocs, 1, "{size:?}: made once");
                }
                let shown: Vec<_> = layers.iter().take(used).map(|l| raw(&l.visual)).collect();
                drop(layers);
                assert_eq!(order(), shown, "{size:?}, frame {frame}");
            }
            assert_eq!(
                resumed, 2,
                "{size:?}: 0 → 1 and 1 → 2 after two frames resume"
            );
            println!("a layer of {size:?}: {:?}", c.last_texture_for_test());
            app.stop();
            // SAFETY: the test's own window.
            let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
        }
    }

    /// A layer's update suspended while the window takes another size: the
    /// frame's first layer, drawn into with none open, ends it and drops the
    /// surface, and the frame makes one of the new size for the layer. A
    /// surface of another size met while another layer is drawn into (as no
    /// frame does) is made again without ending its update, which cannot
    /// end then: the layer is drawn into all the same.
    #[test]
    fn a_layer_suspended_through_a_resize_is_made_again() {
        let Ok(gfx) = crate::gfx::get() else {
            return;
        };
        let (app, c) = see_through();
        c.read_layers_for_test(false);
        let (small, large) = ((240, 160), (320, 200));
        draw(&gfx, &c, small, &[Some(RED), Some(GREEN)]);
        draw(&gfx, &c, small, &[Some(RED)]);
        assert!(
            !c.suspended_for_test(1),
            "not with the frame that takes it out"
        );
        draw(&gfx, &c, small, &[Some(RED)]);
        assert!(c.suspended_for_test(1));
        let old = c.layer_surface_for_test(1).unwrap();

        draw(&gfx, &c, large, &[Some(BLUE), Some(RED)]);
        assert!(ended(&old), "the update suspended in it ended");
        drop(old);
        assert_eq!(c.layer_state_for_test(1), Some((true, Some(2))));
        assert_eq!(c.resumed_for_test(), 0);
        assert_eq!(color_of(&c, 0, large), Some(BLUE));
        assert_eq!(color_of(&c, 1, large), Some(RED));

        draw(&gfx, &c, large, &[Some(GREEN)]);
        draw(&gfx, &c, large, &[Some(GREEN)]);
        assert!(c.suspended_for_test(1));
        c.prepare_layer(&gfx, 0, large).unwrap();
        let target = c.begin_layer(&gfx, 0, 1.0).unwrap();
        fill(&gfx, &c, &target, BLUE);
        c.prepare_layer(&gfx, 1, small).unwrap();
        assert!(!c.suspended_for_test(1));
        let target = c
            .begin_layer(&gfx, 1, 1.0)
            .expect("a layer made again is drawn into");
        fill(&gfx, &c, &target, GREEN);
        c.end_layer(&gfx).unwrap();
        c.arrange(&[None, None], &[1, 2]);
        assert_eq!(c.layer_state_for_test(1), Some((true, Some(3))));
        assert_eq!(color_of(&c, 0, large), Some(BLUE));
        assert_eq!(color_of(&c, 1, small), Some(GREEN));
        app.stop();
        // SAFETY: the test's own window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    /// The window's frames take a layer from one to none: the frame that
    /// draws none takes it out of the tree, and keeps its surface, with no
    /// update suspended in it while DWM may still show its texture.
    #[test]
    fn the_last_layer_leaves_the_tree_with_its_frame() {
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
        // Shown: the window paints the frames it asks for.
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
        // The item goes below the content, which goes into a layer.
        item.insert_before(&surface.root, Some(&content));
        surface.paint();
        settle(&|| c.arranged_count() == 2, "the item and a layer shown");
        assert!(c.holds_arranged());
        assert!(!c.suspended_for_test(0));
        // The item goes, and the layer with the frame.
        item.unparent();
        surface.paint();
        settle(&|| c.arranged_count() == 0, "the layer taken out");
        assert!(!c.holds_arranged());
        assert_eq!(c.layer_state_for_test(0).map(|(made, _)| made), Some(true));
        assert!(
            !c.suspended_for_test(0),
            "not with the frame that takes it out"
        );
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
        frame(&gfx, &c, 1);
        assert_eq!(c.layer_state_for_test(0), Some((true, Some(1))));
        // The next frame makes a fresh surface and shows it (`SetContent`).
        c.release_surfaces();
        assert_eq!(c.layer_state_for_test(0), Some((false, None)));
        frame(&gfx, &c, 1);
        assert_eq!(c.layer_state_for_test(0), Some((true, Some(2))));
        // So does a device loss, with a new surface factory.
        c.device_lost();
        assert!(c.factory.borrow().is_none());
        frame(&gfx, &c, 1);
        assert_eq!(c.layer_state_for_test(0), Some((true, Some(3))));
        app.stop();
        // SAFETY: the test's own window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    /// The surfaces released (a window hidden) or lost with their device
    /// while one holds an update suspended and a layer is drawn into, or
    /// the composition dropped: every update ends (the one open first), the
    /// surfaces go, and the next frame makes them again and draws into
    /// them.
    #[test]
    fn suspended_updates_end_with_their_surfaces() {
        let Ok(gfx) = crate::gfx::get() else {
            return;
        };
        let (app, c) = see_through();
        c.read_layers_for_test(false);
        let size = (240, 160);
        let surfaces = || [0, 1].map(|i| c.layer_surface_for_test(i).unwrap());
        let gone = || [0, 1].map(|i| c.layer_state_for_test(i)) == [Some((false, None)); 2];
        let shows = |colors: [[u8; 3]; 2], made: u64| {
            draw(&gfx, &c, size, &colors.map(Some));
            for (i, color) in colors.into_iter().enumerate() {
                assert_eq!(color_of(&c, i, size), Some(color), "layer {i}");
                assert_eq!(c.layer_state_for_test(i), Some((true, Some(made))));
            }
        };
        // Layer 1's update suspended, layer 0 drawn into (open).
        let suspend_and_open = || {
            draw(&gfx, &c, size, &[Some(RED)]);
            draw(&gfx, &c, size, &[Some(RED)]);
            assert!(c.suspended_for_test(1));
            c.prepare_layer(&gfx, 0, size).unwrap();
            drop(c.begin_layer(&gfx, 0, 1.0).unwrap());
        };

        shows([RED, GREEN], 1);
        suspend_and_open();
        let held = surfaces();
        c.release_surfaces();
        assert!(gone() && !c.suspended_for_test(1));
        assert!(held.iter().all(ended), "both updates ended");
        shows([BLUE, GREEN], 2);

        suspend_and_open();
        let held = surfaces();
        c.device_lost();
        assert!(gone() && !c.suspended_for_test(1));
        assert!(held.iter().all(ended), "both updates ended");
        shows([GREEN, BLUE], 3);

        // A nested tree on the same device, dropped with its layer 1's
        // update suspended and its layer 0 drawn into.
        let nested = Composition::new_nested(&c, &c.root).unwrap();
        draw(&gfx, &nested, size, &[Some(RED), Some(GREEN)]);
        draw(&gfx, &nested, size, &[Some(RED)]);
        draw(&gfx, &nested, size, &[Some(RED)]);
        assert!(nested.suspended_for_test(1));
        nested.prepare_layer(&gfx, 0, size).unwrap();
        drop(nested.begin_layer(&gfx, 0, 1.0).unwrap());
        let held = [0, 1].map(|i| nested.layer_surface_for_test(i).unwrap());
        nested.detach();
        drop(nested);
        assert!(held.iter().all(ended), "both updates ended");
        // The device draws on.
        shows([BLUE, RED], 3);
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
