//! Videos: Media Foundation's media engine in frame server mode.
//!
//! The engine decodes on the thread's Direct3D device (shared through a
//! DXGI device manager, with Direct3D's multithread protection on, since
//! Media Foundation's worker threads use the device too). While a video
//! plays, a frame client of its surface ([`Surface::on_draw_frame`]) asks
//! the engine for a new frame at every display frame (`OnVideoStreamTick`)
//! and copies it into a texture Direct2D draws as a bitmap
//! (`TransferVideoFrame`): the picture is ordinary view content, clipped,
//! transformed and covered like any other.
//!
//! The engine reports to [`Notify`] on its own threads; each notification
//! is posted to the UI thread of its surface ([`UiThread::invoke`]) and finds its
//! video again by surface key and node id, with the serial of the source
//! it was opened for (so a late notification of a replaced source is
//! dropped).
//!
//! Events follow the other platforms: `onLoadStart` when a source opens,
//! `onLoad` with its duration and size once its metadata is known,
//! `onProgress` every `progressUpdateInterval` while playing, `onBuffer`,
//! `onEnd` (including at the end of each loop when `repeat` is set: Media
//! Foundation's `SetLoop` suppresses `MF_MEDIA_ENGINE_EVENT_ENDED` and reports
//! each loop with an unsolicited `MF_MEDIA_ENGINE_EVENT_SEEKING`), `onError`.
//! `controls` draws a control bar of nsh's own (play / pause, a scrubber, the
//! time, mute / unmute) that drives the engine directly, as the platforms'
//! controls do.

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use nsh_core::{Color, EventKind, EventPayload, NodeId, PayloadValue, ResizeMode, VideoProps};
use windows::{
    Win32::{
        Foundation::{RECT, S_OK},
        Graphics::{
            Direct2D::{
                Common::{
                    D2D_SIZE_F, D2D1_ALPHA_MODE_IGNORE, D2D1_FIGURE_BEGIN_FILLED,
                    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN,
                    D2D1_PIXEL_FORMAT,
                },
                D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_SMALL, D2D1_BITMAP_OPTIONS_NONE,
                D2D1_BITMAP_PROPERTIES1, D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_SOLID,
                D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE, D2D1_INTERPOLATION_MODE_LINEAR,
                D2D1_LINE_JOIN_ROUND, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
                D2D1_SWEEP_DIRECTION_CLOCKWISE, ID2D1Bitmap1, ID2D1Factory, ID2D1PathGeometry,
                ID2D1StrokeStyle,
            },
            Direct3D11::{
                D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_DEFAULT, ID3D11Multithread, ID3D11Texture2D,
            },
            DirectWrite::{
                DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_NO_WRAP,
                IDWriteTextFormat,
            },
            Dxgi::{
                Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
                IDXGISurface,
            },
        },
        Media::MediaFoundation::{
            CLSID_MFMediaEngineClassFactory, IMFAttributes, IMFDXGIDeviceManager, IMFMediaEngine,
            IMFMediaEngineClassFactory, IMFMediaEngineNotify, IMFMediaEngineNotify_Impl,
            MF_MEDIA_ENGINE_CALLBACK, MF_MEDIA_ENGINE_DXGI_MANAGER, MF_MEDIA_ENGINE_EVENT,
            MF_MEDIA_ENGINE_EVENT_BUFFERINGENDED, MF_MEDIA_ENGINE_EVENT_BUFFERINGSTARTED,
            MF_MEDIA_ENGINE_EVENT_CANPLAY, MF_MEDIA_ENGINE_EVENT_ENDED,
            MF_MEDIA_ENGINE_EVENT_ERROR, MF_MEDIA_ENGINE_EVENT_FIRSTFRAMEREADY,
            MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA, MF_MEDIA_ENGINE_EVENT_PAUSE,
            MF_MEDIA_ENGINE_EVENT_PLAYING, MF_MEDIA_ENGINE_EVENT_SEEKED,
            MF_MEDIA_ENGINE_EVENT_SEEKING, MF_MEDIA_ENGINE_EVENT_WAITING,
            MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, MF_VERSION, MFARGB, MFCreateAttributes,
            MFCreateDXGIDeviceManager, MFSTARTUP_FULL, MFStartup,
        },
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
    },
    core::{BSTR, HSTRING, Interface, Result, implement},
};

use super::{Emitter, Location, error, locate};
use crate::{
    gfx,
    image::AssetBase,
    input::{Cursor, PointerKind},
    render::{DrawCx, rect_f},
    surface::Surface,
    view::{Hosted, ItemPointer},
    window::UiThread,
};

/// The control bar's height (points).
const BAR: f32 = 40.0;
/// The play / pause and mute / unmute buttons' width (points).
const BUTTON: f32 = 40.0;
/// Gap between the play button and the scrubber track's left end.
const SCRUBBER_LEFT_GAP: f32 = 8.0;
/// Gap between the scrubber track's right end and the time slot.
const SCRUBBER_RIGHT_GAP: f32 = 10.0;
/// Gap between the time slot and the mute button.
const TIME_GAP: f32 = 4.0;
/// Minimum scrubber width before the track collapses on narrow bars.
const MIN_SCRUBBER: f32 = 16.0;
/// Horizontal slack around the scrubber ends for hitting and cursor feedback.
const SCRUBBER_HIT_PAD: f32 = 8.0;
/// How long a paused video waits for the frame it asked for (a seek, the
/// first frame) before the frame client stops (seconds).
const FRAME_WAIT: f64 = 3.0;

/// Completion callback handed to a poster bitmap loader.
type PosterDone = Box<dyn FnOnce(std::result::Result<crate::image::CanvasBitmap, String>)>;

/// A video: its media engine and the picture its view shows.
pub(crate) struct VideoItem {
    me: Weak<Self>,
    emitter: Emitter,
    key: u64,
    id: NodeId,
    engine: RefCell<Option<IMFMediaEngine>>,
    /// Tracks [`VideoItem`]'s own `SetCurrentTime` calls for the current
    /// engine so [`Notify`] can distinguish them from native `SetLoop` seeks.
    seeks: RefCell<Arc<Mutex<SeekTracker>>>,
    /// Bumped with every source opened (and when closed): notifications
    /// for another serial are stale.
    serial: Cell<u64>,
    /// Bumped on every poster request or clear, source change, close, and
    /// first video frame: poster loads for another serial are stale.
    poster_serial: Cell<u64>,
    status: Status,
    /// The props applied (`None` before the first).
    props: RefCell<Option<VideoProps>>,
    /// The last frame.
    frame: RefCell<Option<Frame>>,
    /// The image shown until the first frame.
    poster: RefCell<Option<crate::image::CanvasBitmap>>,
    /// The video's size in pixels.
    natural: Cell<(u32, u32)>,
    /// The frame client runs.
    pumping: Cell<bool>,
    /// A paused video waits for a frame until then (the surface's clock):
    /// after a seek, for the first frame.
    want_frame: Cell<Option<f64>>,
    /// A frame transferred while `engine.IsSeeking()` was still true, so
    /// `MF_MEDIA_ENGINE_EVENT_SEEKED` can stop waiting once the seek finishes.
    seek_frame_transferred: Cell<bool>,
    /// When `onProgress` was last sent.
    progress_at: Cell<f64>,
    /// The scrubber is being dragged.
    scrubbing: Cell<bool>,
}

/// What the engine reported so far.
#[derive(Default)]
struct Status {
    loaded: Cell<bool>,
    /// The first video frame is ready or has been transferred.
    first_frame: Cell<bool>,
    failed: Cell<bool>,
    buffering: Cell<bool>,
    /// Playing was asked for (applied again once the metadata is known).
    playing: Cell<bool>,
    /// Playback reached the end (not looping).
    ended: Cell<bool>,
    /// Muted state (kept when toggled from the control bar across unrelated
    /// prop updates).
    muted: Cell<bool>,
}

/// A frame in a texture shared with Direct2D.
struct Frame {
    texture: ID3D11Texture2D,
    bitmap: ID2D1Bitmap1,
    size: (u32, u32),
    /// The device generation they were made in.
    generation: u64,
    /// A frame was copied into it.
    filled: bool,
}

/// Tracks `SetCurrentTime` seeks initiated by [`VideoItem`] so [`Notify`] can
/// tell them apart from Media Foundation's native `SetLoop(true)` seeks.
///
/// Before `LOADEDMETADATA` (`GetReadyState() == 0`), `IMFMediaEngine` keeps a
/// single initial seek position (default `0.0`) and emits one `SEEKING` /
/// `SEEKED` pair after `LOADEDMETADATA` only when that latest target is `> 0.0`.
/// Once metadata is loaded (`GetReadyState() > 0`), it runs one active seek at
/// a time and coalesces any overlapping `SetCurrentTime` calls made before
/// `SEEKED` into at most one queued follow-up seek.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct SeekTracker {
    metadata_loaded: bool,
    pre_metadata_own: bool,
    /// `Some(true)` while our own seek is between `SEEKING` and `SEEKED`;
    /// `Some(false)` while a native loop seek is between `SEEKING` and `SEEKED`.
    active: Option<bool>,
    /// True between `begin_own_seek` (when no seek was active) and its
    /// `MF_MEDIA_ENGINE_EVENT_SEEKING` notification.
    starting_own: bool,
    /// True when one or more `SetCurrentTime` calls arrived while another seek
    /// was already active; promoted once `SEEKED` finishes that active seek.
    queued_own: bool,
}

impl SeekTracker {
    fn begin_own_seek(&mut self, target: f64, ready_state: u16) -> Self {
        let prev = *self;
        if ready_state > 0 {
            self.metadata_loaded = true;
        }
        if !self.metadata_loaded {
            self.pre_metadata_own = target > 0.0;
        } else if self.active.is_some() {
            self.queued_own = true;
        } else {
            self.starting_own = true;
        }
        prev
    }

    fn observe_event(&mut self, event: MF_MEDIA_ENGINE_EVENT) -> bool {
        match event {
            MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA => {
                self.metadata_loaded = true;
                if std::mem::take(&mut self.pre_metadata_own) {
                    self.starting_own = true;
                }
                false
            }
            MF_MEDIA_ENGINE_EVENT_SEEKING => {
                let own =
                    std::mem::take(&mut self.starting_own) || std::mem::take(&mut self.queued_own);
                self.active = Some(own);
                own
            }
            MF_MEDIA_ENGINE_EVENT_SEEKED => {
                self.active = None;
                if std::mem::take(&mut self.queued_own) {
                    self.starting_own = true;
                }
                false
            }
            _ => false,
        }
    }
}

impl VideoItem {
    pub(crate) fn new(surface: &Rc<Surface>, id: NodeId) -> Rc<Self> {
        Rc::new_cyclic(|me| VideoItem {
            me: me.clone(),
            emitter: Emitter::new(surface, id),
            key: surface.key(),
            id,
            engine: RefCell::new(None),
            seeks: RefCell::default(),
            serial: Cell::new(0),
            poster_serial: Cell::new(0),
            status: Status::default(),
            props: RefCell::new(None),
            frame: RefCell::new(None),
            poster: RefCell::default(),
            natural: Cell::new((0, 0)),
            pumping: Cell::new(false),
            want_frame: Cell::new(None),
            seek_frame_transferred: Cell::new(false),
            progress_at: Cell::new(f64::NEG_INFINITY),
            scrubbing: Cell::new(false),
        })
    }

    pub(crate) fn set(
        self: &Rc<Self>,
        surface: &Rc<Surface>,
        p: &VideoProps,
        base: Option<&AssetBase>,
    ) {
        self.set_with_poster_loader(surface, p, base, crate::image::load_bitmap);
    }

    fn set_with_poster_loader(
        self: &Rc<Self>,
        surface: &Rc<Surface>,
        p: &VideoProps,
        base: Option<&AssetBase>,
        load_poster: impl FnOnce(&Rc<Surface>, &str, f32, PosterDone),
    ) {
        let old = self.props.borrow_mut().take();
        let reopened = old.as_ref().is_none_or(|o| o.source != p.source);
        if reopened {
            self.open(surface, p.source.as_deref(), base);
        }
        // `paused` is acted on when it changes (or for a new source): `Play`
        // on a video that ended starts it over, and one the control bar
        // paused would play on, whenever another prop (the volume, say)
        // changed.
        let toggled = reopened || old.as_ref().is_none_or(|o| o.paused != p.paused);
        let mute_changed = reopened || old.as_ref().is_none_or(|o| o.muted != p.muted);
        *self.props.borrow_mut() = Some(p.clone());
        if toggled {
            self.status.playing.set(!p.paused);
        }
        if mute_changed {
            self.status.muted.set(p.muted);
        }
        if reopened || old.as_ref().is_none_or(|o| o.poster != p.poster) {
            self.show_poster_with(surface, p.poster.as_deref(), load_poster);
        }
        let rate = rate_update(reopened, old.as_ref().map(|o| o.rate), p.rate);
        if rate.warn {
            log::warn!(target: "js", "video: invalid playback rate {}, using 1.0", p.rate);
        }
        let engine = self.engine.borrow().clone();
        if let Some(engine) = engine {
            // SAFETY: calls on a live engine, from the thread that made it.
            unsafe {
                if mute_changed {
                    let _ = engine.SetMuted(self.status.muted.get());
                }
                let _ = engine.SetVolume(p.volume.clamp(0.0, 1.0) as f64);
                let _ = engine.SetLoop(p.repeat);
                if let Some(rate) = rate.apply {
                    let _ = engine.SetDefaultPlaybackRate(rate);
                    let _ = engine.SetPlaybackRate(rate);
                }
                if toggled && p.paused {
                    let _ = engine.Pause();
                } else if toggled && !self.status.failed.get() {
                    if self.status.ended.replace(false) || engine.IsEnded().as_bool() {
                        self.set_current_time(&engine, 0.0);
                    }
                    let _ = engine.Play();
                }
            }
            let active =
                self.status.playing.get() && !self.status.ended.get() && !self.status.failed.get();
            let waiting = active && !self.status.loaded.get();
            self.set_buffering(waiting);
            if active {
                self.pump(surface);
            }
        }
        self.changed(surface);
    }

    /// Advances the poster generation counter, invalidating any in-flight
    /// poster loads.
    fn bump_poster_serial(&self) {
        self.poster_serial
            .set(self.poster_serial.get().wrapping_add(1));
    }

    /// Invalidates in-flight poster loads and removes any shown poster,
    /// marking the view changed when an active poster was cleared.
    fn clear_poster(&self, surface: Option<&Surface>) {
        self.bump_poster_serial();
        if self.poster.borrow_mut().take().is_some()
            && let Some(surface) = surface
        {
            self.changed(surface);
        }
    }

    /// Whether the video has produced a first frame that supersedes any poster.
    fn poster_replaced(&self) -> bool {
        self.status.first_frame.get() || self.frame.borrow().as_ref().is_some_and(|f| f.filled)
    }

    /// Applies the completed result of poster request `(serial, poster_serial)`
    /// if it still matches the current source and poster request and no video
    /// frame has replaced the poster.
    fn apply_poster_load(
        &self,
        serial: u64,
        poster_serial: u64,
        result: std::result::Result<crate::image::CanvasBitmap, String>,
        name: &str,
    ) {
        if self.serial.get() != serial
            || self.poster_serial.get() != poster_serial
            || self.poster_replaced()
        {
            return;
        }
        match result {
            Ok(bitmap) => {
                *self.poster.borrow_mut() = Some(bitmap);
                if let Some(surface) = self.surface() {
                    self.changed(&surface);
                }
            }
            Err(message) => log::warn!("video poster {name}: {message}"),
        }
    }

    /// Shows `source` (an image) under the video until its first frame,
    /// loading the bitmap with `load_poster`.
    fn show_poster_with(
        self: &Rc<Self>,
        surface: &Rc<Surface>,
        source: Option<&str>,
        load_poster: impl FnOnce(&Rc<Surface>, &str, f32, PosterDone),
    ) {
        self.clear_poster(Some(surface));
        // The first frame is there: it replaces the poster.
        if self.poster_replaced() {
            return;
        }
        let Some(source) = source else { return };
        let scale = surface.scale();
        let serial = self.serial.get();
        let poster_serial = self.poster_serial.get();
        let weak = Rc::downgrade(self);
        let name = source.to_owned();
        load_poster(
            surface,
            source,
            scale,
            Box::new(move |result| {
                if let Some(item) = weak.upgrade() {
                    item.apply_poster_load(serial, poster_serial, result, &name);
                }
            }),
        );
    }

    /// Opens `source` (or nothing).
    fn open(
        self: &Rc<Self>,
        surface: &Rc<Surface>,
        source: Option<&str>,
        base: Option<&AssetBase>,
    ) {
        self.close();
        // Drop the previous source's frame and poster so they do not cover
        // or outlive the next source; `close()` alone keeps them for removal
        // animations.
        self.frame.borrow_mut().take();
        self.clear_poster(Some(surface));
        let Some(source) = source else { return };
        let location = match locate(source, base) {
            Some(location) => location,
            None => {
                self.status.failed.set(true);
                let message = format!("{source}: no asset directory to resolve it from");
                self.emitter.emit(EventKind::Error, || error(message));
                return;
            }
        };
        let url = location.url();
        let serial = self.serial.get();
        let seeks = self.seeks.borrow().clone();
        let engine = match make_engine(self.key, surface.ui_thread(), self.id, serial, seeks) {
            Ok(engine) => engine,
            Err(err) => {
                self.status.failed.set(true);
                log::warn!(target: "js", "video {source}: cannot create a media engine: {err}");
                let message = format!("cannot play videos: {}", err.message());
                self.emitter.emit(EventKind::Error, || error(message));
                return;
            }
        };
        self.emitter
            .emit(EventKind::LoadStart, || EventPayload::None);
        // SAFETY: a call on the engine just made.
        if let Err(err) = unsafe { engine.SetSource(&BSTR::from(url.as_str())) } {
            self.status.failed.set(true);
            // SAFETY: shuts down the engine that will not be stored.
            unsafe {
                let _ = engine.Shutdown();
            }
            let message = format!("{source}: {}", err.message());
            self.emitter.emit(EventKind::Error, || error(message));
            return;
        }
        if matches!(location, Location::Path(ref p) if !p.exists()) {
            log::warn!(target: "js", "video {source}: no such file");
        }
        *self.engine.borrow_mut() = Some(engine);
        self.want_frame.set(Some(surface.clock() + FRAME_WAIT));
    }

    /// Stops the engine and forgets the source (the last frame stays, for
    /// a removal animation).
    pub(crate) fn close(&self) {
        self.serial.set(self.serial.get().wrapping_add(1));
        self.bump_poster_serial();
        *self.seeks.borrow_mut() = Arc::default();
        // Take the engine out first: `Shutdown` pumps the thread's messages,
        // and a paint dispatched there reads `self.engine` for the controls,
        // so no borrow may be held across these calls (#3758).
        let engine = self.engine.borrow_mut().take();
        if let Some(engine) = engine {
            // SAFETY: calls on a live engine; it is not used afterwards.
            unsafe {
                let _ = engine.Pause();
                let _ = engine.Shutdown();
            }
        }
        for flag in [
            &self.status.loaded,
            &self.status.first_frame,
            &self.status.failed,
            &self.status.buffering,
            &self.status.ended,
        ] {
            flag.set(false);
        }
        self.natural.set((0, 0));
        self.want_frame.set(None);
        self.seek_frame_transferred.set(false);
        self.progress_at.set(f64::NEG_INFINITY);
    }

    /// Seeks `engine` to `seconds`, recording the call in [`SeekTracker`] and
    /// rolling back if `SetCurrentTime` fails so failed seeks never suppress a
    /// later loop `onEnd`.
    fn set_current_time(&self, engine: &IMFMediaEngine, seconds: f64) {
        let target = seconds.max(0.0);
        // SAFETY: query on a live engine.
        let ready = unsafe { engine.GetReadyState() };
        let seeks = self.seeks.borrow().clone();
        let prev = seeks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .begin_own_seek(target, ready);
        // SAFETY: call on a live engine with no borrows or locks held.
        if unsafe { engine.SetCurrentTime(target) }.is_err() {
            *seeks.lock().unwrap_or_else(PoisonError::into_inner) = prev;
        }
    }

    pub(crate) fn seek(self: &Rc<Self>, seconds: f64) {
        if !seconds.is_finite() || self.status.failed.get() {
            return;
        }
        let engine = self.engine.borrow().clone();
        if let Some(engine) = engine {
            // SAFETY: calls on a live engine.
            let was_ended =
                self.status.ended.replace(false) || unsafe { engine.IsEnded().as_bool() };
            self.seek_frame_transferred.set(false);
            self.set_current_time(&engine, seconds);
            if !self.status.failed.get() {
                if was_ended && self.status.playing.get() {
                    // SAFETY: a call on a live engine.
                    let _ = unsafe { engine.Play() };
                }
                if let Some(surface) = self.surface() {
                    self.request_frame(&surface);
                }
            }
        }
    }

    fn set_buffering(&self, buffering: bool) {
        if self.status.buffering.replace(buffering) != buffering {
            self.emitter
                .emit(EventKind::Buffer, || buffer_payload(buffering));
        }
    }

    #[cfg(test)]
    fn notified(
        self: &Rc<Self>,
        surface: &Rc<Surface>,
        serial: u64,
        event: u32,
        param1: usize,
        param2: u32,
    ) {
        let own_seek = if serial == self.serial.get() {
            let seeks = self.seeks.borrow().clone();
            seeks
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .observe_event(MF_MEDIA_ENGINE_EVENT(event as i32))
        } else {
            false
        };
        self.notified_with(surface, serial, event, param1, param2, own_seek);
    }

    /// A notification of the engine, on the main thread. `own_seek` was
    /// classified when [`Notify`] received `MF_MEDIA_ENGINE_EVENT_SEEKING`.
    fn notified_with(
        self: &Rc<Self>,
        surface: &Rc<Surface>,
        serial: u64,
        event: u32,
        param1: usize,
        param2: u32,
        own_seek: bool,
    ) {
        if serial != self.serial.get() {
            return;
        }
        let Some(engine) = self.engine.borrow().clone() else {
            return;
        };
        let event = MF_MEDIA_ENGINE_EVENT(event as i32);
        match event {
            MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA => {
                if self.status.loaded.replace(true) || self.status.failed.get() {
                    return;
                }
                let (mut w, mut h) = (0u32, 0u32);
                // SAFETY: calls on a live engine with out pointers to locals.
                let duration = unsafe {
                    let _ = engine.GetNativeVideoSize(Some(&mut w), Some(&mut h));
                    engine.GetDuration()
                };
                self.natural.set((w, h));
                // Playing asked for before the source was ready.
                // SAFETY: as above.
                unsafe {
                    if self.status.playing.get() && engine.IsPaused().as_bool() {
                        let _ = engine.Play();
                    }
                }
                self.set_buffering(false);
                self.emitter
                    .emit(EventKind::Load, || load_payload(duration, w, h));
                self.request_frame(surface);
            }
            MF_MEDIA_ENGINE_EVENT_PLAYING => {
                self.status.ended.set(false);
                if self.status.loaded.get() {
                    self.set_buffering(false);
                }
                self.pump(surface);
            }
            MF_MEDIA_ENGINE_EVENT_CANPLAY | MF_MEDIA_ENGINE_EVENT_BUFFERINGENDED => {
                if self.status.loaded.get() {
                    self.set_buffering(false);
                }
            }
            MF_MEDIA_ENGINE_EVENT_WAITING | MF_MEDIA_ENGINE_EVENT_BUFFERINGSTARTED => {
                if self.status.playing.get() && !self.status.failed.get() {
                    self.set_buffering(true);
                }
            }
            MF_MEDIA_ENGINE_EVENT_FIRSTFRAMEREADY => {
                self.status.first_frame.set(true);
                self.clear_poster(Some(surface));
                self.request_frame(surface);
            }
            MF_MEDIA_ENGINE_EVENT_SEEKING => {
                self.seek_frame_transferred.set(false);
                self.request_frame(surface);
                let repeat = self.props.borrow().as_ref().is_some_and(|p| p.repeat);
                if !own_seek && repeat && !self.status.failed.get() && !self.status.ended.get() {
                    self.emitter.emit(EventKind::End, || EventPayload::None);
                }
            }
            MF_MEDIA_ENGINE_EVENT_SEEKED => {
                // SAFETY: a call on a live engine.
                let still_seeking = unsafe { engine.IsSeeking().as_bool() };
                if !still_seeking && self.seek_frame_transferred.replace(false) {
                    if video_stream_tick(&engine) && self.transfer(&engine) {
                        self.changed(surface);
                    }
                    self.want_frame.set(None);
                } else {
                    self.request_frame(surface);
                }
            }
            MF_MEDIA_ENGINE_EVENT_PAUSE => self.changed(surface),
            MF_MEDIA_ENGINE_EVENT_ENDED => {
                if self.status.failed.get() || self.status.ended.get() {
                    return;
                }
                let repeat = self.props.borrow().as_ref().is_some_and(|p| p.repeat);
                if !repeat {
                    self.status.ended.set(true);
                    self.emitter.emit(EventKind::End, || EventPayload::None);
                }
                if serial == self.serial.get() {
                    self.changed(surface);
                }
            }
            MF_MEDIA_ENGINE_EVENT_ERROR => {
                if self.status.failed.replace(true) {
                    return;
                }
                let message = media_error(param1 as u16, param2 as i32);
                let source = self
                    .props
                    .borrow()
                    .as_ref()
                    .and_then(|p| p.source.clone())
                    .unwrap_or_default();
                log::warn!(target: "js", "video {source}: {message}");
                self.set_buffering(false);
                self.emitter.emit(EventKind::Error, || error(message));
            }
            _ => {}
        }
    }

    /// Arms `want_frame` and starts the frame client so paused loads and seeks
    /// call `OnVideoStreamTick` until a frame arrives or `FRAME_WAIT` elapses.
    fn request_frame(&self, surface: &Rc<Surface>) {
        self.want_frame.set(Some(surface.clock() + FRAME_WAIT));
        self.pump(surface);
    }

    /// Runs the frame client (once) while the video plays or waits for a
    /// frame.
    fn pump(&self, surface: &Rc<Surface>) {
        if self.pumping.replace(true) {
            return;
        }
        let weak: Weak<Self> = self.me.clone();
        surface.on_draw_frame(move |surface, now| {
            let Some(item) = weak.upgrade() else {
                return false;
            };
            let keep = item.tick(surface, now);
            if !keep {
                item.pumping.set(false);
            }
            keep
        });
    }

    /// One display frame while pumping: copies a new video frame, reports
    /// progress. False when there is nothing more to do.
    fn tick(&self, surface: &Surface, now: f64) -> bool {
        let Some(engine) = self.engine.borrow().clone() else {
            return false;
        };
        let fresh = video_stream_tick(&engine);
        let transferred = fresh && self.transfer(&engine);
        // SAFETY: calls on a live engine.
        let (paused, ended, seeking) = unsafe {
            (
                engine.IsPaused().as_bool(),
                engine.IsEnded().as_bool(),
                engine.IsSeeking().as_bool(),
            )
        };
        if transferred {
            if seeking {
                self.seek_frame_transferred.set(true);
            } else {
                self.seek_frame_transferred.set(false);
                self.want_frame.set(None);
            }
            self.changed(surface);
        }
        let playing = !paused && !ended && !self.status.ended.get();
        if playing && self.status.loaded.get() {
            let interval = self
                .props
                .borrow()
                .as_ref()
                .map_or(0.25, |p| (p.progress_interval_ms.max(16.0) / 1000.0) as f64);
            if now - self.progress_at.get() >= interval {
                self.progress_at.set(now);
                // SAFETY: as above.
                let (time, duration) = unsafe { (engine.GetCurrentTime(), engine.GetDuration()) };
                self.emitter
                    .emit(EventKind::Progress, || progress_payload(time, duration));
                // The control bar's time and scrubber move with it.
                if self.controls() {
                    self.changed(surface);
                }
            }
        }
        playing || self.want_frame.get().is_some_and(|until| now < until)
    }

    /// Copies the engine's current frame into the texture (made again for
    /// a new size or device).
    fn transfer(&self, engine: &IMFMediaEngine) -> bool {
        let (mut w, mut h) = (0u32, 0u32);
        // SAFETY: a call on a live engine with out pointers to locals.
        let _ = unsafe { engine.GetNativeVideoSize(Some(&mut w), Some(&mut h)) };
        if w == 0 || h == 0 {
            return false;
        }
        self.natural.set((w, h));
        let Ok(gfx) = gfx::get() else { return false };
        let generation = gfx::generation();
        let mut slot = self.frame.borrow_mut();
        if slot
            .as_ref()
            .is_none_or(|f| f.size != (w, h) || f.generation != generation)
        {
            *slot = match make_frame(&gfx, (w, h), generation) {
                Ok(frame) => Some(frame),
                Err(err) => {
                    log::warn!("video: cannot make a frame texture: {err}");
                    return false;
                }
            };
        }
        let Some(frame) = slot.as_mut() else {
            return false;
        };
        let rect = RECT {
            left: 0,
            top: 0,
            right: w as i32,
            bottom: h as i32,
        };
        let black = MFARGB {
            rgbBlue: 0,
            rgbGreen: 0,
            rgbRed: 0,
            rgbAlpha: 255,
        };
        let was_filled = frame.filled;
        // SAFETY: the texture is a render target of the engine's device,
        // as large as `rect`.
        let transferred =
            match unsafe { engine.TransferVideoFrame(&frame.texture, None, &rect, Some(&black)) } {
                Ok(()) => {
                    frame.filled = true;
                    true
                }
                Err(err) => {
                    log::debug!("video: frame not transferred: {err}");
                    false
                }
            };
        drop(slot);
        if transferred && (!was_filled || !self.status.first_frame.get()) {
            self.status.first_frame.set(true);
            self.clear_poster(None);
        }
        transferred
    }

    fn controls(&self) -> bool {
        self.props.borrow().as_ref().is_some_and(|p| p.controls)
    }

    fn bar_shown(&self, size: (f32, f32)) -> bool {
        self.controls() && size.0 >= BUTTON + 24.0 && size.1 >= BAR
    }

    fn resize_mode(&self) -> ResizeMode {
        self.props
            .borrow()
            .as_ref()
            .map_or(ResizeMode::Contain, |p| p.resize_mode)
    }

    /// Current time and duration (seconds; 0 when unknown).
    fn times(&self) -> (f64, f64) {
        let Some(engine) = self.engine.borrow().clone() else {
            return (0.0, 0.0);
        };
        // SAFETY: calls on a live engine.
        let (t, d) = unsafe { (engine.GetCurrentTime(), engine.GetDuration()) };
        (finite(t), finite(d))
    }

    fn playing(&self) -> bool {
        if self.status.ended.get() {
            return false;
        }
        let Some(engine) = self.engine.borrow().clone() else {
            return false;
        };
        // SAFETY: calls on a live engine.
        unsafe { !engine.IsPaused().as_bool() && !engine.IsEnded().as_bool() }
    }

    fn muted(&self) -> bool {
        if let Some(engine) = self.engine.borrow().clone() {
            // SAFETY: a call on a live engine.
            unsafe { engine.GetMuted().as_bool() }
        } else {
            self.status.muted.get()
        }
    }

    fn toggle_mute(&self) {
        if self.status.failed.get() {
            return;
        }
        let next = !self.muted();
        self.status.muted.set(next);
        if let Some(engine) = self.engine.borrow().clone() {
            // SAFETY: a call on a live engine.
            unsafe {
                let _ = engine.SetMuted(next);
            }
        }
    }

    /// Seeks to where `x` falls on the scrubber of a bar `width` wide.
    fn scrub(&self, surface: &Rc<Surface>, x: f32, width: f32) {
        if self.status.failed.get() {
            return;
        }
        let (time, duration) = self.times();
        let Some((start, end)) = bar_layout(width, time, duration).scrubber else {
            return;
        };
        let Some(engine) = self.engine.borrow().clone() else {
            return;
        };
        if duration > 0.0 && end > start {
            self.status.ended.set(false);
            self.seek_frame_transferred.set(false);
            let fraction = ((x - start) / (end - start)).clamp(0.0, 1.0) as f64;
            self.set_current_time(&engine, fraction * duration);
            self.request_frame(surface);
        }
    }

    fn surface(&self) -> Option<Rc<Surface>> {
        Surface::by_key(self.key)
    }

    /// What the video shows changed: its view alone draws again, in the
    /// window it is in. [`crate::view::NshView::changed`] rather than
    /// `redraw`, for a shader on the video's own view to take it again.
    fn changed(&self, surface: &Surface) {
        if let Some(view) = super::view_of(surface, self.id) {
            view.changed();
        }
    }

    fn draw_bar(&self, cx: &mut DrawCx<'_>, size: (f32, f32)) {
        if !self.bar_shown(size) {
            return;
        }
        let (w, h) = size;
        let top = h - BAR;
        let dc = cx.dc;
        // SAFETY: Direct2D calls between BeginDraw and EndDraw.
        unsafe {
            dc.FillRectangle(
                &rect_f(0.0, top, w, BAR),
                cx.solid(Color::rgba(0, 0, 0, 140)),
            );
        }
        let white = Color::rgba(255, 255, 255, 255);
        let (time, duration) = self.times();
        let layout = bar_layout(w, time, duration);
        // Play / pause.
        let (cx0, cy) = ((layout.play.0 + layout.play.1) / 2.0, top + BAR / 2.0);
        if self.playing() {
            for dx in [-5.0, 2.0] {
                let r = D2D1_ROUNDED_RECT {
                    rect: rect_f(cx0 + dx, cy - 7.0, 3.5, 14.0),
                    radiusX: 1.0,
                    radiusY: 1.0,
                };
                // SAFETY: as above.
                unsafe { dc.FillRoundedRectangle(&r, cx.solid(white)) };
            }
        } else {
            // SAFETY: COM calls on the live factory and context; the sink
            // is closed before the geometry is drawn.
            unsafe {
                if let Ok(path) = cx.gfx.factory.CreatePathGeometry()
                    && let Ok(sink) = path.Open()
                {
                    let p = |x: f32, y: f32| windows_numerics::Vector2 { X: x, Y: y };
                    sink.BeginFigure(p(cx0 - 5.0, cy - 8.0), D2D1_FIGURE_BEGIN_FILLED);
                    sink.AddLine(p(cx0 + 8.0, cy));
                    sink.AddLine(p(cx0 - 5.0, cy + 8.0));
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    if sink.Close().is_ok() {
                        dc.FillGeometry(&path, cx.solid(white), None);
                    }
                }
            }
        }
        // The scrubber.
        if let Some((start, end)) = layout.scrubber
            && end > start
        {
            let fraction = if duration > 0.0 {
                (time / duration).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            let track = |x0: f32, x1: f32| D2D1_ROUNDED_RECT {
                rect: rect_f(x0, cy - 2.0, (x1 - x0).max(0.0), 4.0),
                radiusX: 2.0,
                radiusY: 2.0,
            };
            let knob = start + (end - start) * fraction;
            // SAFETY: as above.
            unsafe {
                dc.FillRoundedRectangle(
                    &track(start, end),
                    cx.solid(Color::rgba(255, 255, 255, 90)),
                );
                dc.FillRoundedRectangle(&track(start, knob), cx.solid(white));
                let r = if self.scrubbing.get() { 7.0 } else { 6.0 };
                dc.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: windows_numerics::Vector2 { X: knob, Y: cy },
                        radiusX: r,
                        radiusY: r,
                    },
                    cx.solid(white),
                );
            }
        }
        // The time.
        if let Some((left, right)) = layout.time
            && let Some(format) = time_format()
        {
            let text: Vec<u16> = format!("{} / {}", clock(time), clock(duration))
                .encode_utf16()
                .collect();
            // SAFETY: as above, with a valid string and format.
            unsafe {
                dc.DrawText(
                    &text,
                    &format,
                    &rect_f(left, top, right - left, BAR),
                    cx.solid(white),
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
        // Mute / unmute.
        if let Some((left, right)) = layout.mute {
            draw_mute_icon(cx, (left + right) / 2.0, cy, self.muted(), white);
        }
    }
}

impl Hosted for VideoItem {
    fn draw(&self, cx: &mut DrawCx<'_>, size: (f32, f32)) {
        let (w, h) = size;
        cx.push_clip_rect(0.0, 0.0, w, h);
        let frame = self.frame.borrow();
        if let Some(frame) = frame
            .as_ref()
            .filter(|f| f.filled && f.generation == gfx::generation())
        {
            let natural = (frame.size.0 as f32, frame.size.1 as f32);
            let (x, y, fw, fh) = fit(self.resize_mode(), natural, size);
            // SAFETY: a Direct2D call between BeginDraw and EndDraw, with a
            // bitmap of the context's device.
            unsafe {
                cx.dc.DrawBitmap(
                    &frame.bitmap,
                    Some(&rect_f(x, y, fw, fh)),
                    1.0,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    None,
                    None,
                );
            }
        } else if let Some(poster) = &*self.poster.borrow()
            && let Some(bitmap) = poster.frame.bitmap(cx.dc)
        {
            let (x, y, fw, fh) = poster_rect(poster, self.resize_mode(), size);
            // SAFETY: a Direct2D call between BeginDraw and EndDraw, with a
            // bitmap of the context's device.
            unsafe {
                cx.dc.DrawBitmap(
                    &bitmap,
                    Some(&rect_f(x, y, fw, fh)),
                    1.0,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    None,
                    None,
                );
            }
        }
        drop(frame);
        if self.controls() {
            self.draw_bar(cx, size);
        }
        cx.pop();
    }

    fn clips_to_bounds(&self) -> bool {
        // `draw` clips the poster, the picture and the control bar.
        true
    }

    fn hit(&self, x: f32, y: f32, size: (f32, f32)) -> bool {
        // Only the drawn control bar: touches elsewhere go to the view.
        self.bar_shown(size) && x >= 0.0 && x < size.0 && y >= size.1 - BAR && y < size.1
    }

    fn pointer(&self, event: &ItemPointer) -> bool {
        let Some(surface) = self.surface() else {
            return false;
        };
        let Some(width) = super::view_of(&surface, self.id).map(|v| v.state().frame.size.width.0)
        else {
            return false;
        };
        match event.kind {
            PointerKind::Down => {
                let (time, duration) = self.times();
                let layout = bar_layout(width, time, duration);
                match layout.hit(event.x) {
                    Some(BarHit::Play) => {
                        let engine = self.engine.borrow().clone();
                        if let Some(engine) = engine {
                            // SAFETY: calls on a live engine.
                            unsafe {
                                if self.playing() {
                                    self.status.playing.set(false);
                                    let _ = engine.Pause();
                                } else if !self.status.failed.get() {
                                    self.status.playing.set(true);
                                    if self.status.ended.replace(false)
                                        || engine.IsEnded().as_bool()
                                    {
                                        self.set_current_time(&engine, 0.0);
                                    }
                                    let _ = engine.Play();
                                }
                            }
                        }
                    }
                    Some(BarHit::Mute) => self.toggle_mute(),
                    Some(BarHit::Scrubber) if !self.status.failed.get() => {
                        self.scrubbing.set(true);
                        self.scrub(&surface, event.x, width);
                    }
                    _ => {}
                }
            }
            PointerKind::Move if self.scrubbing.get() => self.scrub(&surface, event.x, width),
            PointerKind::Up | PointerKind::Cancel => self.scrubbing.set(false),
            _ => return false,
        }
        self.changed(&surface);
        true
    }

    fn cursor(&self, x: f32, y: f32) -> Option<Cursor> {
        let surface = self.surface()?;
        let size = super::view_of(&surface, self.id).map(|v| {
            let s = v.state().frame.size;
            (s.width.0, s.height.0)
        })?;
        if !self.hit(x, y, size) {
            return None;
        }
        if self.scrubbing.get() {
            return Some(Cursor::Hand);
        }
        let (time, duration) = self.times();
        let layout = bar_layout(size.0, time, duration);
        Some(match layout.hit(x) {
            Some(BarHit::Play | BarHit::Scrubber | BarHit::Mute) => Cursor::Hand,
            None => Cursor::Arrow,
        })
    }
}

/// Interactive regions inside the control bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BarHit {
    Play,
    Scrubber,
    Mute,
}

/// Horizontal spans (points) for each control-bar slot.
#[derive(Debug, Clone, Copy, PartialEq)]
struct BarLayout {
    play: (f32, f32),
    scrubber: Option<(f32, f32)>,
    time: Option<(f32, f32)>,
    mute: Option<(f32, f32)>,
}

impl BarLayout {
    fn hit(&self, x: f32) -> Option<BarHit> {
        if x >= self.play.0 && x < self.play.1 {
            return Some(BarHit::Play);
        }
        if let Some((left, right)) = self.mute
            && x >= left
            && x < right
        {
            return Some(BarHit::Mute);
        }
        if let Some((start, end)) = self.scrubber {
            let left = (start - SCRUBBER_HIT_PAD).max(self.play.1);
            let right = match (self.time, self.mute) {
                (Some((tl, _)), _) => (end + SCRUBBER_HIT_PAD).min(tl),
                (None, Some((ml, _))) => (end + SCRUBBER_HIT_PAD).min(ml),
                (None, None) => end + SCRUBBER_HIT_PAD,
            };
            if x >= left && x <= right {
                return Some(BarHit::Scrubber);
            }
        }
        None
    }
}

/// Widest digit count needed for hours in either `time` or `duration` (`0`
/// below one hour).
fn hour_digits(time: f64, duration: f64) -> usize {
    let to_secs = |v: f64| {
        if v.is_finite() && v > 0.0 {
            v.floor() as u64
        } else {
            0
        }
    };
    let max_h = (to_secs(time) / 3600).max(to_secs(duration) / 3600);
    if max_h == 0 {
        0
    } else {
        max_h.to_string().len()
    }
}

/// Worst-case time string for the bucket of `time` and `duration` so the time
/// slot stays steady during playback without truncating hour timestamps.
fn time_template(time: f64, duration: f64) -> String {
    let digits = hour_digits(time, duration);
    if digits == 0 {
        "88:88 / 88:88".to_owned()
    } else {
        let h = "8".repeat(digits);
        format!("{h}:88:88 / {h}:88:88")
    }
}

/// Measured horizontal width for the time slot (points), cached per hour-digit
/// bucket on the current thread.
fn time_slot_width(time: f64, duration: f64) -> f32 {
    thread_local! {
        static CACHE: RefCell<Vec<(usize, f32)>> = const { RefCell::new(Vec::new()) };
    }
    let digits = hour_digits(time, duration);
    if let Some((_, w)) = CACHE.with(|c| c.borrow().iter().copied().find(|(d, _)| *d == digits)) {
        return w;
    }
    let template = time_template(time, duration);
    let width =
        measure_time_text(&template).unwrap_or_else(|| (template.len() as f32 * 6.5).ceil()) + 4.0;
    CACHE.with(|c| c.borrow_mut().push((digits, width)));
    width
}

fn measure_time_text(text: &str) -> Option<f32> {
    let format = time_format()?;
    let wide: Vec<u16> = text.encode_utf16().collect();
    // SAFETY: plain DirectWrite calls with a valid string and format.
    unsafe {
        let layout = gfx::dwrite()
            .CreateTextLayout(&wide, &format, 1000.0, BAR)
            .ok()?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut metrics).ok()?;
        Some(
            metrics
                .widthIncludingTrailingWhitespace
                .max(metrics.width)
                .ceil(),
        )
    }
}

fn bar_layout_with_time_width(width: f32, time_w: f32) -> BarLayout {
    let play = (0.0, BUTTON);
    let mute = (width >= BUTTON * 2.0).then_some((width - BUTTON, width));
    let right = mute.map_or(width, |(l, _)| l);
    let scrubber_start = BUTTON + SCRUBBER_LEFT_GAP;
    let time_right = right - TIME_GAP;
    let time_left = time_right - time_w;
    let time = (mute.is_some() && time_left - SCRUBBER_RIGHT_GAP - scrubber_start >= MIN_SCRUBBER)
        .then_some((time_left, time_right));
    let scrubber_end = match time {
        Some((tl, _)) => tl - SCRUBBER_RIGHT_GAP,
        None => right - SCRUBBER_LEFT_GAP,
    };
    let scrubber = (mute.is_some() && scrubber_end - scrubber_start >= MIN_SCRUBBER)
        .then_some((scrubber_start, scrubber_end));
    BarLayout {
        play,
        scrubber,
        time,
        mute,
    }
}

fn bar_layout(width: f32, time: f64, duration: f64) -> BarLayout {
    bar_layout_with_time_width(width, time_slot_width(time, duration))
}

/// Origin-centered Direct2D resources for the control bar's mute button,
/// cached per UI thread and cleared with the last surface.
struct MuteGlyphs {
    generation: u64,
    speaker: ID2D1PathGeometry,
    waves: ID2D1PathGeometry,
    stroke: ID2D1StrokeStyle,
}

/// Draws the white speaker glyph (with an `x` when muted or two sound-wave
/// arcs otherwise) centered at `(mx, cy)`.
fn draw_mute_icon(cx: &mut DrawCx<'_>, mx: f32, cy: f32, muted: bool, color: Color) {
    let Some(glyphs) = mute_glyphs(cx.gfx) else {
        return;
    };
    let p = |x: f32, y: f32| windows_numerics::Vector2 { X: x, Y: y };
    let brush = cx.solid(color);
    let mut prev = windows_numerics::Matrix3x2::identity();
    // SAFETY: Direct2D calls between BeginDraw and EndDraw; the saved transform
    // is restored before returning.
    unsafe {
        cx.dc.GetTransform(&mut prev);
        let shifted = windows_numerics::Matrix3x2::translation(mx, cy) * prev;
        cx.dc.SetTransform(&shifted);
        cx.dc.FillGeometry(&glyphs.speaker, brush, None);
        if muted {
            cx.dc
                .DrawLine(p(2.5, -3.0), p(7.5, 3.0), brush, 1.6, Some(&glyphs.stroke));
            cx.dc
                .DrawLine(p(7.5, -3.0), p(2.5, 3.0), brush, 1.6, Some(&glyphs.stroke));
        } else {
            cx.dc
                .DrawGeometry(&glyphs.waves, brush, 1.5, Some(&glyphs.stroke));
        }
        cx.dc.SetTransform(&prev);
    }
}

/// Builds or reuses the thread's cached mute-icon geometries and stroke style.
fn mute_glyphs(gfx: &gfx::Gfx) -> Option<MuteGlyphs> {
    let generation = gfx::generation();
    MUTE_GLYPHS.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some(glyphs) = &*slot
            && glyphs.generation == generation
        {
            return Some(MuteGlyphs {
                generation: glyphs.generation,
                speaker: glyphs.speaker.clone(),
                waves: glyphs.waves.clone(),
                stroke: glyphs.stroke.clone(),
            });
        }
        let p = |x: f32, y: f32| windows_numerics::Vector2 { X: x, Y: y };
        let props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 10.0,
            dashStyle: D2D1_DASH_STYLE_SOLID,
            dashOffset: 0.0,
        };
        // SAFETY: COM calls on the live factory; every sink is closed before
        // returning its geometry.
        let built = unsafe {
            let speaker = gfx.factory.CreatePathGeometry().ok()?;
            let sink = speaker.Open().ok()?;
            sink.BeginFigure(p(-7.5, -2.5), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(p(-4.0, -2.5));
            sink.AddLine(p(0.0, -6.0));
            sink.AddLine(p(0.0, 6.0));
            sink.AddLine(p(-4.0, 2.5));
            sink.AddLine(p(-7.5, 2.5));
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close().ok()?;

            let waves = gfx.factory.CreatePathGeometry().ok()?;
            let sink = waves.Open().ok()?;
            let arc = |x: f32, half_h: f32, radius: f32| D2D1_ARC_SEGMENT {
                point: p(x, half_h),
                size: D2D_SIZE_F {
                    width: radius,
                    height: radius,
                },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            };
            sink.BeginFigure(p(2.5, -2.8), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&arc(2.5, 2.8, 3.5));
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.BeginFigure(p(5.0, -5.2), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&arc(5.0, 5.2, 6.5));
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close().ok()?;

            let stroke = ID2D1Factory::CreateStrokeStyle(&gfx.factory, &props, None).ok()?;
            MuteGlyphs {
                generation,
                speaker: speaker.into(),
                waves: waves.into(),
                stroke,
            }
        };
        let cloned = MuteGlyphs {
            generation: built.generation,
            speaker: built.speaker.clone(),
            waves: built.waves.clone(),
            stroke: built.stroke.clone(),
        };
        *slot = Some(built);
        Some(cloned)
    })
}

/// Where a picture of `natural` size goes in a box of `size` (x, y, width,
/// height).
fn fit(mode: ResizeMode, natural: (f32, f32), size: (f32, f32)) -> (f32, f32, f32, f32) {
    let (nw, nh) = natural;
    let (w, h) = size;
    if nw <= 0.0 || nh <= 0.0 || matches!(mode, ResizeMode::Stretch) {
        return (0.0, 0.0, w, h);
    }
    let s = match mode {
        ResizeMode::Cover => (w / nw).max(h / nh),
        // Natural size (cropped where larger).
        ResizeMode::Center => 1.0,
        // Shrunk to fit, never enlarged.
        ResizeMode::ScaleDown => (w / nw).min(h / nh).min(1.0),
        _ => (w / nw).min(h / nh),
    };
    let (fw, fh) = (nw * s, nh * s);
    ((w - fw) / 2.0, (h - fh) / 2.0, fw, fh)
}

/// Where `poster` goes in a box of `size` points `(x, y, width, height)`.
fn poster_rect(
    poster: &crate::image::CanvasBitmap,
    mode: ResizeMode,
    size: (f32, f32),
) -> (f32, f32, f32, f32) {
    let scale = if poster.scale.is_finite() && poster.scale > 0.0 {
        poster.scale
    } else {
        1.0
    };
    let natural = (
        poster.frame.size().0 as f32 / scale,
        poster.frame.size().1 as f32 / scale,
    );
    fit(mode, natural, size)
}

/// A time for the control bar: `m:ss`, `h:mm:ss` from an hour on.
fn clock(seconds: f64) -> String {
    let total = if seconds.is_finite() && seconds > 0.0 {
        seconds.floor() as u64
    } else {
        0
    };
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// `x`, or 0 when it is not a finite number (live streams have no
/// duration).
fn finite(x: f64) -> f64 {
    if x.is_finite() { x } else { 0.0 }
}

/// Playback-rate decision for one [`VideoItem::set`] call.
#[derive(Debug, Clone, Copy, PartialEq)]
struct RateUpdate {
    /// Rate to apply to `IMFMediaEngine`, or `None` when the engine already
    /// holds the effective rate.
    apply: Option<f64>,
    /// True when the caller supplied a new invalid rate and should be warned.
    warn: bool,
}

/// Normalizes a requested playback rate for Media Foundation, returning
/// `(effective_rate, valid)`. Non-finite or non-positive rates fall back to
/// `1.0`: `0` would freeze the picture rather than pause it, and non-finite
/// values are invalid for `IMFMediaEngine`.
fn effective_rate(rate: f32) -> (f64, bool) {
    if rate.is_finite() && rate > 0.0 {
        (f64::from(rate), true)
    } else {
        (1.0, false)
    }
}

/// Decides whether `IMFMediaEngine`'s playback rate needs updating and whether
/// to log an invalid-rate warning. A freshly opened engine starts at `1.0`.
fn rate_update(reopened: bool, old: Option<f32>, new: f32) -> RateUpdate {
    let (rate, valid) = effective_rate(new);
    let prev = if reopened {
        1.0
    } else {
        old.map_or(1.0, |o| effective_rate(o).0)
    };
    let same_raw = old.is_some_and(|o| (o.is_nan() && new.is_nan()) || o == new);
    RateUpdate {
        apply: (rate != prev).then_some(rate),
        warn: !valid && !same_raw,
    }
}

fn load_payload(duration: f64, width: u32, height: u32) -> EventPayload {
    EventPayload::Map(vec![
        ("duration", PayloadValue::Number(finite(duration))),
        ("width", PayloadValue::Number(width as f64)),
        ("height", PayloadValue::Number(height as f64)),
    ])
}

fn progress_payload(time: f64, duration: f64) -> EventPayload {
    EventPayload::Map(vec![
        ("currentTime", PayloadValue::Number(finite(time))),
        ("duration", PayloadValue::Number(finite(duration))),
    ])
}

fn buffer_payload(buffering: bool) -> EventPayload {
    EventPayload::Map(vec![("isBuffering", PayloadValue::Bool(buffering))])
}

/// What a media engine error means, for apps.
fn media_error(code: u16, hr: i32) -> String {
    let what = match code {
        1 => "Loading was aborted.",
        2 => "A network error stopped the download.",
        3 => "The video cannot be decoded.",
        4 => "The source cannot be played (unsupported format, or not found).",
        5 => "The video is encrypted.",
        _ => "The video cannot be played.",
    };
    if hr == 0 {
        what.to_owned()
    } else {
        format!("{what} (0x{:08X})", hr as u32)
    }
}

/// Polls `IMFMediaEngine::OnVideoStreamTick`, returning true only on `S_OK`
/// (a new frame is ready; `S_FALSE` means no new frame).
fn video_stream_tick(engine: &IMFMediaEngine) -> bool {
    let mut pts = 0i64;
    // SAFETY: a call on a live engine; S_FALSE (no new frame) is a
    // success code `windows` would not tell apart, hence the raw call.
    unsafe { (Interface::vtable(engine).OnVideoStreamTick)(engine.as_raw(), &mut pts) == S_OK }
}

/// Media Foundation, started once for the process.
fn mf_started() -> bool {
    static STARTED: OnceLock<bool> = OnceLock::new();
    *STARTED.get_or_init(|| {
        // SAFETY: process-wide startup; never shut down (the process may
        // play videos until it exits).
        match unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) } {
            Ok(()) => true,
            Err(err) => {
                log::error!("cannot start Media Foundation: {err}");
                false
            }
        }
    })
}

thread_local! {
    /// The device manager media engines decode with: the thread's Direct3D
    /// device, its reset token, and the device generation it holds.
    static MANAGER: RefCell<Option<(IMFDXGIDeviceManager, u32, u64)>> = const { RefCell::new(None) };
    /// Cached origin-centered geometries and stroke style for the control bar's
    /// mute icon.
    static MUTE_GLYPHS: RefCell<Option<MuteGlyphs>> = const { RefCell::new(None) };
    /// [`time_format`], kept from its first use.
    static TIME_FORMAT: RefCell<Option<Option<IDWriteTextFormat>>> = const { RefCell::new(None) };
}

pub(super) fn clear_thread_cache() {
    let _ = MANAGER.try_with(|slot| slot.borrow_mut().take());
    let _ = MUTE_GLYPHS.try_with(|slot| slot.borrow_mut().take());
    let _ = TIME_FORMAT.try_with(|slot| slot.borrow_mut().take());
}

/// The thread's DXGI device manager, holding the current device.
fn device_manager() -> Result<IMFDXGIDeviceManager> {
    let gfx = gfx::get()?;
    let generation = gfx::generation();
    MANAGER.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some((manager, token, held)) = &mut *slot {
            if *held != generation {
                protect(&gfx);
                // SAFETY: a call on a live manager with its own token.
                unsafe { manager.ResetDevice(&gfx.d3d, *token)? };
                *held = generation;
            }
            return Ok(manager.clone());
        }
        protect(&gfx);
        let mut token = 0u32;
        let mut manager = None;
        // SAFETY: out pointers to locals.
        unsafe { MFCreateDXGIDeviceManager(&mut token, &mut manager)? };
        let manager = manager.ok_or_else(|| {
            windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL)
        })?;
        // SAFETY: a call on the manager just made.
        unsafe { manager.ResetDevice(&gfx.d3d, token)? };
        *slot = Some((manager.clone(), token, generation));
        Ok(manager)
    })
}

/// Media Foundation decodes on the device from its own threads: Direct3D
/// must serialize the immediate context.
fn protect(gfx: &gfx::Gfx) {
    // SAFETY: plain COM calls on the live device.
    unsafe {
        if let Ok(context) = gfx.d3d.GetImmediateContext()
            && let Ok(mt) = context.cast::<ID3D11Multithread>()
        {
            let _ = mt.SetMultithreadProtected(true);
        }
    }
}

/// A media engine reporting to a [`Notify`] for video `id` of surface
/// `key` (which lives on `ui`), source `serial`.
fn make_engine(
    key: u64,
    ui: UiThread,
    id: NodeId,
    serial: u64,
    seeks: Arc<Mutex<SeekTracker>>,
) -> Result<IMFMediaEngine> {
    if !mf_started() {
        return Err(windows::core::Error::from_hresult(
            windows::Win32::Foundation::E_FAIL,
        ));
    }
    let manager = device_manager()?;
    let notify: IMFMediaEngineNotify = Notify {
        key,
        ui,
        id,
        serial,
        seeks,
    }
    .into();
    // SAFETY: COM calls with valid attributes; the factory needs Media
    // Foundation started (above).
    unsafe {
        let mut attributes: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attributes, 3)?;
        let attributes = attributes.ok_or_else(|| {
            windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL)
        })?;
        attributes.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &manager)?;
        attributes.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
        attributes.SetUINT32(
            &MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT,
            DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32,
        )?;
        let factory: IMFMediaEngineClassFactory =
            CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
        factory.CreateInstance(0, &attributes)
    }
}

/// A BGRA texture of `size` pixels and the Direct2D bitmap on it.
fn make_frame(gfx: &gfx::Gfx, size: (u32, u32), generation: u64) -> Result<Frame> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size.0,
        Height: size.1,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    // SAFETY: COM calls on the live devices with a valid description.
    unsafe {
        let mut texture = None;
        gfx.d3d.CreateTexture2D(&desc, None, Some(&mut texture))?;
        let texture: ID3D11Texture2D = texture.ok_or_else(|| {
            windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL)
        })?;
        let surface: IDXGISurface = texture.cast()?;
        let bitmap = gfx.dc.CreateBitmapFromDxgiSurface(
            &surface,
            Some(&D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                colorContext: std::mem::ManuallyDrop::new(None),
            }),
        )?;
        Ok(Frame {
            texture,
            bitmap,
            size,
            generation,
            filled: false,
        })
    }
}

/// The control bar's time format, made once per thread.
fn time_format() -> Option<IDWriteTextFormat> {
    TIME_FORMAT.with_borrow_mut(|format| {
        format
            // SAFETY: plain DirectWrite calls with valid strings.
            .get_or_insert_with(|| unsafe {
                let format = gfx::dwrite()
                    .CreateTextFormat(
                        &HSTRING::from("Segoe UI"),
                        None,
                        DWRITE_FONT_WEIGHT_NORMAL,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        12.0,
                        &HSTRING::new(),
                    )
                    .ok()?;
                let _ = format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
                let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                Some(format)
            })
            .clone()
    })
}

/// Receives the media engine's notifications (on Media Foundation's
/// threads) and posts them to the surface's UI thread.
#[implement(IMFMediaEngineNotify)]
struct Notify {
    key: u64,
    /// The UI thread of the surface, where notifications return to.
    ui: UiThread,
    id: NodeId,
    serial: u64,
    seeks: Arc<Mutex<SeekTracker>>,
}

impl IMFMediaEngineNotify_Impl for Notify_Impl {
    fn EventNotify(&self, event: u32, param1: usize, param2: u32) -> Result<()> {
        let own_seek = self
            .seeks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .observe_event(MF_MEDIA_ENGINE_EVENT(event as i32));
        let (key, id, serial) = (self.key, self.id, self.serial);
        self.ui.invoke(move || {
            let Some(surface) = Surface::by_key(key) else {
                return;
            };
            let item = match surface.native.hosts.try_borrow() {
                Ok(hosts) => match hosts.get(&id) {
                    Some(super::Host::Video(item)) => Some(item.clone()),
                    _ => None,
                },
                Err(_) => None,
            };
            if let Some(item) = item {
                item.notified_with(&surface, serial, event, param1, param2, own_seek);
            }
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_times() {
        assert_eq!(clock(0.0), "0:00");
        assert_eq!(clock(5.9), "0:05");
        assert_eq!(clock(75.0), "1:15");
        assert_eq!(clock(3725.0), "1:02:05");
        assert_eq!(clock(f64::NAN), "0:00");
        assert_eq!(clock(f64::INFINITY), "0:00");
    }

    #[test]
    fn fits_pictures() {
        let natural = (1920.0, 1080.0);
        assert_eq!(
            fit(ResizeMode::Stretch, natural, (100.0, 100.0)),
            (0.0, 0.0, 100.0, 100.0)
        );
        let (x, y, w, h) = fit(ResizeMode::Contain, natural, (320.0, 320.0));
        assert_eq!((x, w), (0.0, 320.0));
        assert!((h - 180.0).abs() < 1e-3 && (y - 70.0).abs() < 1e-3);
        let (x, y, w, h) = fit(ResizeMode::Cover, natural, (320.0, 320.0));
        assert_eq!((y, h), (0.0, 320.0));
        assert!(w > 320.0 && x < 0.0);
        // Center and scale-down never enlarge; center never shrinks.
        for mode in [ResizeMode::Center, ResizeMode::ScaleDown] {
            assert_eq!(
                fit(mode, (100.0, 50.0), (400.0, 200.0)),
                (150.0, 75.0, 100.0, 50.0)
            );
        }
        assert_eq!(
            fit(ResizeMode::Center, (800.0, 400.0), (400.0, 200.0)),
            (-200.0, -100.0, 800.0, 400.0)
        );
        // No size yet: the box.
        assert_eq!(
            fit(ResizeMode::Contain, (0.0, 0.0), (10.0, 20.0)),
            (0.0, 0.0, 10.0, 20.0)
        );
    }

    #[test]
    fn makes_payloads() {
        assert_eq!(
            load_payload(f64::NAN, 640, 360),
            EventPayload::Map(vec![
                ("duration", PayloadValue::Number(0.0)),
                ("width", PayloadValue::Number(640.0)),
                ("height", PayloadValue::Number(360.0)),
            ])
        );
        assert_eq!(
            progress_payload(1.5, 10.0),
            EventPayload::Map(vec![
                ("currentTime", PayloadValue::Number(1.5)),
                ("duration", PayloadValue::Number(10.0)),
            ])
        );
        assert_eq!(
            buffer_payload(true),
            EventPayload::Map(vec![("isBuffering", PayloadValue::Bool(true))])
        );
    }

    #[test]
    fn words_media_errors() {
        assert_eq!(media_error(3, 0), "The video cannot be decoded.");
        assert_eq!(
            media_error(4, 0xC00D36C4u32 as i32),
            "The source cannot be played (unsupported format, or not found). (0xC00D36C4)"
        );
    }

    #[test]
    fn time_template_and_slot_width_fit_hour_durations() {
        assert_eq!(time_template(0.0, 59.0), "88:88 / 88:88");
        assert_eq!(time_template(12.0, 3599.0), "88:88 / 88:88");
        assert_eq!(time_template(0.0, 3600.0), "8:88:88 / 8:88:88");
        assert_eq!(time_template(3725.0, 5025.0), "8:88:88 / 8:88:88");
        assert_eq!(time_template(3600.0, 36000.0), "88:88:88 / 88:88:88");

        let short_w = time_slot_width(0.0, 120.0);
        let hour_w = time_slot_width(0.0, 5025.0);
        let hour_mid_w = time_slot_width(3725.0, 5025.0);
        let ten_hour_w = time_slot_width(3605.0, 45930.0);
        assert_eq!(
            hour_w, hour_mid_w,
            "slot width stays steady during playback"
        );
        assert!(hour_w > short_w);
        assert!(ten_hour_w > hour_w);

        let one_hour_text = measure_time_text("1:02:05 / 1:45:30").expect("measured 1h text");
        let ten_hour_text = measure_time_text("10:02:05 / 12:45:30").expect("measured 10h text");
        assert!(
            one_hour_text <= hour_w,
            "1h text {one_hour_text} exceeds slot {hour_w}"
        );
        assert!(
            ten_hour_text <= ten_hour_w,
            "10h text {ten_hour_text} exceeds slot {ten_hour_w}"
        );
    }

    #[test]
    fn lays_out_control_bar_across_widths() {
        for (time, duration) in [(12.0, 120.0), (3725.0, 5025.0), (36005.0, 45930.0)] {
            let layout = bar_layout(400.0, time, duration);
            let (sl, sr) = layout.scrubber.expect("scrubber visible at 400pt");
            let (tl, tr) = layout.time.expect("time visible at 400pt");
            let (ml, mr) = layout.mute.expect("mute visible at 400pt");
            assert_eq!(layout.play, (0.0, BUTTON));
            assert!(sl > layout.play.1);
            assert!(sr < tl);
            assert!(tr < ml);
            assert_eq!(mr, 400.0);
        }

        // Narrow bar keeps play, scrubber, and mute by collapsing the time first.
        let narrow = bar_layout_with_time_width(200.0, 104.0);
        assert_eq!(narrow.play, (0.0, BUTTON));
        assert_eq!(narrow.scrubber, Some((48.0, 152.0)));
        assert!(narrow.time.is_none());
        assert_eq!(narrow.mute, Some((160.0, 200.0)));

        // Very narrow bar keeps play and mute only.
        let tiny = bar_layout_with_time_width(100.0, 104.0);
        assert_eq!(tiny.play, (0.0, BUTTON));
        assert!(tiny.scrubber.is_none());
        assert!(tiny.time.is_none());
        assert_eq!(tiny.mute, Some((60.0, 100.0)));

        // Below two buttons wide, only play remains.
        let minimal = bar_layout_with_time_width(64.0, 70.0);
        assert_eq!(minimal.play, (0.0, BUTTON));
        assert!(minimal.scrubber.is_none());
        assert!(minimal.time.is_none());
        assert!(minimal.mute.is_none());

        // Every optional slot stays shown once a narrower width shows it, and
        // shown slots never overlap.
        for (time, duration) in [(12.0, 120.0), (3725.0, 5025.0), (36005.0, 45930.0)] {
            let mut saw_mute = false;
            let mut saw_scrubber = false;
            let mut saw_time = false;
            for width in 64..=400 {
                let w = width as f32;
                let layout = bar_layout(w, time, duration);
                assert_eq!(layout.play, (0.0, BUTTON));
                assert!(
                    !saw_mute || layout.mute.is_some(),
                    "mute disappeared at {w}pt for duration {duration}"
                );
                assert!(
                    !saw_scrubber || layout.scrubber.is_some(),
                    "scrubber disappeared at {w}pt for duration {duration}"
                );
                assert!(
                    !saw_time || layout.time.is_some(),
                    "time disappeared at {w}pt for duration {duration}"
                );
                saw_mute |= layout.mute.is_some();
                saw_scrubber |= layout.scrubber.is_some();
                saw_time |= layout.time.is_some();

                let mut edge = layout.play.1;
                if let Some((sl, sr)) = layout.scrubber {
                    assert!(sl > edge && sr - sl >= MIN_SCRUBBER);
                    edge = sr;
                }
                if let Some((tl, tr)) = layout.time {
                    assert!(tl > edge && tr > tl);
                    edge = tr;
                }
                if let Some((ml, mr)) = layout.mute {
                    assert!(ml >= edge && mr == w);
                }
            }
        }
    }

    #[test]
    fn clear_thread_cache_releases_the_control_bars_resources() {
        with_test_video(|_surface, _item| {
            let gfx = gfx::get().expect("test Direct3D/Direct2D device");
            assert!(mute_glyphs(&gfx).is_some());
            assert!(MUTE_GLYPHS.with(|slot| slot.borrow().is_some()));
            assert!(time_format().is_some());
            assert!(TIME_FORMAT.with(|slot| slot.borrow().is_some()));

            clear_thread_cache();
            assert!(MUTE_GLYPHS.with(|slot| slot.borrow().is_none()));
            assert!(TIME_FORMAT.with(|slot| slot.borrow().is_none()));
        });
    }

    fn mount_test_video(
        width: f32,
        height: f32,
    ) -> (Rc<crate::app::AppView>, NodeId, Rc<VideoItem>) {
        let app = crate::app::AppView::new(None, Default::default()).unwrap();
        let surface = app.surface();
        let id = 2;
        surface.apply(&nsh_core::MountBatch {
            items: vec![
                nsh_core::MountItem::Create {
                    id,
                    kind: nsh_core::ViewKind::View,
                },
                nsh_core::MountItem::Insert {
                    parent: nsh_core::ROOT_ID,
                    child: id,
                    before: None,
                },
                nsh_core::MountItem::Frame {
                    id,
                    frame: crate::geom::rect(0.0, 0.0, width, height),
                },
            ],
        });
        let item = VideoItem::new(surface, id);
        (app, id, item)
    }

    #[test]
    fn control_bar_hit_regions_and_cursors() {
        let (app, _id, item) = mount_test_video(400.0, 200.0);
        let surface = app.surface();
        item.set(
            surface,
            &VideoProps {
                controls: true,
                ..Default::default()
            },
            None,
        );
        let layout = bar_layout(400.0, 0.0, 0.0);
        let (sl, sr) = layout.scrubber.expect("scrubber");
        let (tl, tr) = layout.time.expect("time");
        let (ml, mr) = layout.mute.expect("mute");
        let bar_y = 200.0 - BAR / 2.0;

        assert_eq!(item.cursor(20.0, 10.0), None);
        assert_eq!(item.cursor(20.0, bar_y), Some(Cursor::Hand));
        assert_eq!(item.cursor((sl + sr) / 2.0, bar_y), Some(Cursor::Hand));
        assert_eq!(item.cursor((tl + tr) / 2.0, bar_y), Some(Cursor::Arrow));
        assert_eq!(item.cursor((ml + mr) / 2.0, bar_y), Some(Cursor::Hand));

        item.close();
        // SAFETY: test app host window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    #[test]
    fn mute_toggle_works_and_survives_unrelated_prop_updates() {
        let (app, _id, item) = mount_test_video(400.0, 200.0);
        let surface = app.surface();
        let mut props = VideoProps {
            source: Some("https://example.invalid/clip.mp4".into()),
            controls: true,
            muted: false,
            volume: 1.0,
            ..Default::default()
        };
        item.set(surface, &props, None);
        assert!(item.engine.borrow().is_some(), "expected live media engine");
        let engine_muted = |item: &VideoItem| {
            let engine = item.engine.borrow().clone().expect("live media engine");
            // SAFETY: query on the live engine from the thread that made it.
            unsafe { engine.GetMuted().as_bool() }
        };
        assert!(!item.muted());
        assert!(!engine_muted(&item));

        let layout = bar_layout(400.0, 0.0, 0.0);
        let (tl, tr) = layout.time.expect("time");
        let (ml, mr) = layout.mute.expect("mute");
        let down_at = |x: f32| ItemPointer {
            kind: PointerKind::Down,
            x,
            y: BAR / 2.0,
            clicks: 1,
            modifiers: crate::input::Modifiers::default(),
            button: 0,
            pointer: 1,
            touch: false,
            pen: false,
        };

        // Clicking the time label neither toggles mute nor starts scrubbing.
        assert!(item.pointer(&down_at((tl + tr) / 2.0)));
        assert!(!item.muted());
        assert!(!engine_muted(&item));
        assert!(!item.scrubbing.get());

        // Clicking mute flips the live engine and survives unrelated prop updates.
        assert!(item.pointer(&down_at((ml + mr) / 2.0)));
        assert!(item.muted());
        assert!(engine_muted(&item));
        props.volume = 0.5;
        props.rate = 1.5;
        props.paused = true;
        item.set(surface, &props, None);
        assert!(item.muted());
        assert!(engine_muted(&item));

        // Explicit `muted` prop changes still apply to the live engine.
        props.muted = true;
        item.set(surface, &props, None);
        assert!(item.muted());
        assert!(engine_muted(&item));
        props.muted = false;
        item.set(surface, &props, None);
        assert!(!item.muted());
        assert!(!engine_muted(&item));

        // Opening a new source resets control-bar mute back to `props.muted`.
        assert!(item.pointer(&down_at((ml + mr) / 2.0)));
        assert!(item.muted());
        assert!(engine_muted(&item));
        props.source = Some("https://example.invalid/next.mp4".into());
        item.set(surface, &props, None);
        assert!(item.engine.borrow().is_some(), "expected reopened engine");
        assert!(!item.muted());
        assert!(!engine_muted(&item));

        // Failed video ignores mute toggle clicks.
        item.status.failed.set(true);
        assert!(item.pointer(&down_at((ml + mr) / 2.0)));
        assert!(!item.muted());
        assert!(!engine_muted(&item));

        item.close();
        // SAFETY: test app host window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    fn with_test_video(f: impl FnOnce(&Rc<Surface>, &Rc<VideoItem>)) {
        let app = crate::app::AppView::new(None, Default::default()).unwrap();
        let surface = app.surface();
        let item = VideoItem::new(surface, 1);
        f(surface, &item);
        item.close();
        // SAFETY: test app host window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    #[test]
    fn control_bar_hit_matches_drawn_bar_bounds() {
        with_test_video(|surface, item| {
            item.set(
                surface,
                &VideoProps {
                    controls: true,
                    ..Default::default()
                },
                None,
            );
            assert!(!item.hit(10.0, 10.0, (BUTTON + 23.0, BAR)));
            assert!(!item.hit(10.0, 10.0, (BUTTON + 24.0, BAR - 1.0)));
            assert!(!item.hit(10.0, 0.0, (200.0, 100.0)));
            assert!(!item.hit(200.0, 90.0, (200.0, 100.0)));
            assert!(item.hit(10.0, 60.0, (200.0, 100.0)));
            assert!(item.hit(199.0, 99.0, (200.0, 100.0)));
        });
    }

    #[test]
    fn open_clears_stale_frame_while_close_keeps_it() {
        with_test_video(|surface, item| {
            let gfx = gfx::get().expect("test Direct3D/Direct2D device");
            let mut frame = make_frame(&gfx, (2, 2), gfx::generation()).expect("frame");
            frame.filled = true;
            *item.frame.borrow_mut() = Some(frame);
            item.status.ended.set(true);

            item.close();
            assert!(item.frame.borrow().is_some());
            assert!(!item.status.ended.get());

            item.status.ended.set(true);
            item.open(surface, None, None);
            assert!(item.frame.borrow().is_none());
            assert!(!item.status.ended.get());
        });
    }

    #[test]
    fn open_clears_engine_and_want_frame_on_failure() {
        with_test_video(|surface, item| {
            let gfx = gfx::get().expect("test Direct3D/Direct2D device");
            let mut frame = make_frame(&gfx, (2, 2), gfx::generation()).expect("frame");
            frame.filled = true;
            *item.frame.borrow_mut() = Some(frame);

            item.open(surface, Some("asset:/missing.mp4"), None);
            assert!(item.status.failed.get());
            assert!(item.engine.borrow().is_none());
            assert!(item.want_frame.get().is_none());
            assert!(item.frame.borrow().is_none());
        });
    }

    #[test]
    fn set_preserves_control_bar_pause_across_unrelated_prop_updates() {
        with_test_video(|surface, item| {
            let mut props = VideoProps {
                paused: false,
                volume: 1.0,
                ..Default::default()
            };
            item.set(surface, &props, None);
            assert!(item.status.playing.get());

            // Simulate pausing via the control bar while `props.paused` stays false.
            item.status.playing.set(false);
            props.volume = 0.5;
            props.muted = true;
            item.set(surface, &props, None);
            assert!(!item.status.playing.get());

            props.paused = true;
            item.set(surface, &props, None);
            assert!(!item.status.playing.get());

            props.paused = false;
            item.set(surface, &props, None);
            assert!(item.status.playing.get());
        });
    }

    #[test]
    fn normalizes_playback_rates() {
        assert_eq!(effective_rate(0.5), (0.5, true));
        assert_eq!(effective_rate(1.0), (1.0, true));
        assert_eq!(effective_rate(2.0), (2.0, true));
        assert_eq!(effective_rate(0.0), (1.0, false));
        assert_eq!(effective_rate(-0.0), (1.0, false));
        assert_eq!(effective_rate(-1.5), (1.0, false));
        assert_eq!(effective_rate(f32::NAN), (1.0, false));
        assert_eq!(effective_rate(f32::INFINITY), (1.0, false));
        assert_eq!(effective_rate(f32::NEG_INFINITY), (1.0, false));
    }

    #[test]
    fn plans_playback_rate_updates() {
        // Fresh engine starts at 1.0: only non-default rates need COM calls.
        assert_eq!(
            rate_update(true, None, 1.0),
            RateUpdate {
                apply: None,
                warn: false,
            }
        );
        assert_eq!(
            rate_update(true, None, 2.0),
            RateUpdate {
                apply: Some(2.0),
                warn: false,
            }
        );
        assert_eq!(
            rate_update(true, Some(2.0), 2.0),
            RateUpdate {
                apply: Some(2.0),
                warn: false,
            }
        );
        assert_eq!(
            rate_update(true, Some(2.0), 1.0),
            RateUpdate {
                apply: None,
                warn: false,
            }
        );

        // Unrelated prop updates skip redundant rate calls; valid changes apply.
        assert_eq!(
            rate_update(false, Some(2.0), 2.0),
            RateUpdate {
                apply: None,
                warn: false,
            }
        );
        assert_eq!(
            rate_update(false, Some(1.0), 2.0),
            RateUpdate {
                apply: Some(2.0),
                warn: false,
            }
        );
        assert_eq!(
            rate_update(false, Some(2.0), 1.0),
            RateUpdate {
                apply: Some(1.0),
                warn: false,
            }
        );

        // Invalid rate from non-default resets to 1.0 and warns once.
        assert_eq!(
            rate_update(false, Some(2.0), 0.0),
            RateUpdate {
                apply: Some(1.0),
                warn: true,
            }
        );
        assert_eq!(
            rate_update(false, Some(0.0), 0.0),
            RateUpdate {
                apply: None,
                warn: false,
            }
        );
        assert_eq!(
            rate_update(false, Some(0.0), -0.0),
            RateUpdate {
                apply: None,
                warn: false,
            }
        );
        assert_eq!(
            rate_update(false, Some(0.0), -1.0),
            RateUpdate {
                apply: None,
                warn: true,
            }
        );
        assert_eq!(
            rate_update(false, Some(1.0), 0.0),
            RateUpdate {
                apply: None,
                warn: true,
            }
        );

        // Non-finite rates fall back to 1.0 and do not re-warn while unchanged.
        assert_eq!(
            rate_update(false, Some(2.0), f32::INFINITY),
            RateUpdate {
                apply: Some(1.0),
                warn: true,
            }
        );
        assert_eq!(
            rate_update(false, Some(f32::INFINITY), f32::INFINITY),
            RateUpdate {
                apply: None,
                warn: false,
            }
        );
        assert_eq!(
            rate_update(true, None, f32::NAN),
            RateUpdate {
                apply: None,
                warn: true,
            }
        );
        assert_eq!(
            rate_update(false, Some(f32::NAN), f32::NAN),
            RateUpdate {
                apply: None,
                warn: false,
            }
        );
        assert_eq!(
            rate_update(false, Some(f32::NAN), -f32::NAN),
            RateUpdate {
                apply: None,
                warn: false,
            }
        );
        assert_eq!(
            rate_update(false, Some(2.0), f32::NAN),
            RateUpdate {
                apply: Some(1.0),
                warn: true,
            }
        );
        assert_eq!(
            rate_update(true, Some(0.0), 0.0),
            RateUpdate {
                apply: None,
                warn: false,
            }
        );
    }

    #[test]
    fn seek_ignores_non_finite_seconds() {
        with_test_video(|_surface, item| {
            for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
                item.status.ended.set(true);
                item.seek(value);
                assert!(item.status.ended.get(), "seek({value}) must return early");
            }
        });
    }

    #[test]
    fn set_handles_invalid_and_changed_playback_rates() {
        with_test_video(|surface, item| {
            let mut props = VideoProps {
                paused: false,
                rate: 1.0,
                ..Default::default()
            };
            item.set(surface, &props, None);
            assert!(item.status.playing.get());
            assert_eq!(item.props.borrow().as_ref().map(|p| p.rate), Some(1.0));

            for rate in [2.0, 0.0, -1.5, f32::INFINITY, f32::NEG_INFINITY, 1.5] {
                props.rate = rate;
                item.set(surface, &props, None);
                assert!(item.status.playing.get());
                assert_eq!(item.props.borrow().as_ref().map(|p| p.rate), Some(rate));
            }

            props.rate = f32::NAN;
            item.set(surface, &props, None);
            assert!(
                item.props
                    .borrow()
                    .as_ref()
                    .is_some_and(|p| p.rate.is_nan())
            );

            props.volume = 0.5;
            props.controls = true;
            item.set(surface, &props, None);
            assert!(item.status.playing.get());
            assert!(
                item.props
                    .borrow()
                    .as_ref()
                    .is_some_and(|p| p.rate.is_nan())
            );
        });
    }

    /// Whatever changes in a video draws its own view again, whole, in the
    /// window it is in: not the rest of that window, and nothing in the
    /// app's other windows.
    #[test]
    fn a_change_draws_only_the_video_again() {
        use nsh_core::{MountItem, ROOT_ID, ViewKind};

        use crate::app_window::tests::{has_test_damage, open_test_window, take_test_damage};

        const WINDOW: NodeId = 7;
        const IN_MAIN: NodeId = 20;
        const IN_WINDOW: NodeId = 21;

        let app = crate::app::AppView::new(None, Default::default()).unwrap();
        let surface = app.surface();
        surface.resized((800, 600), 1.0);
        open_test_window(surface, WINDOW, None);
        let mut items = Vec::new();
        for (parent, id) in [(ROOT_ID, IN_MAIN), (WINDOW, IN_WINDOW)] {
            items.extend([
                MountItem::Create {
                    id,
                    kind: ViewKind::Video,
                },
                MountItem::Insert {
                    parent,
                    child: id,
                    before: None,
                },
                MountItem::Frame {
                    id,
                    frame: crate::geom::rect(20.0, 30.0, 400.0, 200.0),
                },
            ]);
        }
        surface.apply(&nsh_core::MountBatch { items });
        let props = VideoProps {
            source: Some("https://example.invalid/clip.mp4".into()),
            controls: true,
            paused: true,
            ..Default::default()
        };
        let video = |id| match surface.native.hosts.borrow().get(&id) {
            Some(super::super::Host::Video(item)) => item.clone(),
            _ => panic!("no video {id}"),
        };
        let press = |item: &VideoItem, kind| {
            let (start, end) = bar_layout(400.0, 0.0, 0.0).scrubber.expect("scrubber");
            assert!(item.pointer(&ItemPointer {
                kind,
                x: (start + end) / 2.0,
                y: 200.0 - BAR / 2.0,
                clicks: 1,
                modifiers: crate::input::Modifiers::default(),
                button: 0,
                pointer: 1,
                touch: false,
                pen: false,
            }));
        };
        let notify = |item: &Rc<VideoItem>, event: MF_MEDIA_ENGINE_EVENT| {
            item.notified(surface, item.serial.get(), event.0 as u32, 0, 0);
        };
        type Change<'a> = (&'a str, &'a dyn Fn(&Rc<VideoItem>));
        let changes: [Change<'_>; 6] = [
            ("new props", &|item| {
                item.set(
                    surface,
                    &VideoProps {
                        resize_mode: ResizeMode::Cover,
                        ..props.clone()
                    },
                    None,
                );
            }),
            ("scrubbing", &|item| press(item, PointerKind::Down)),
            ("the end of scrubbing", &|item| press(item, PointerKind::Up)),
            ("a pause", &|item| notify(item, MF_MEDIA_ENGINE_EVENT_PAUSE)),
            ("the end", &|item| notify(item, MF_MEDIA_ENGINE_EVENT_ENDED)),
            ("another source", &|item| {
                item.set(
                    surface,
                    &VideoProps {
                        source: None,
                        ..props.clone()
                    },
                    None,
                );
            }),
        ];

        for id in [IN_MAIN, IN_WINDOW] {
            let item = video(id);
            let view = surface.view(id).expect("its view");
            item.set(surface, &props, None);
            assert!(item.engine.borrow().is_some(), "expected live media engine");
            for (what, change) in &changes {
                let _ = surface.take_damage();
                let _ = take_test_damage(surface, WINDOW);
                let before = view.changes();
                change(&item);
                let in_main = id == IN_MAIN;
                assert_eq!(surface.has_damage(), in_main, "{what}: main window");
                assert_eq!(
                    has_test_damage(surface, WINDOW),
                    !in_main,
                    "{what}: the app's own window"
                );
                assert!(
                    view.changes() > before,
                    "{what}: a shader picturing the video takes it again"
                );
                let damage = if in_main {
                    surface.take_damage()
                } else {
                    take_test_damage(surface, WINDOW)
                };
                let damage = damage.unwrap_or_else(|| panic!("{what}: the whole window"));
                assert!(
                    damage.iter().any(|d| d.left <= 20.0
                        && d.top <= 30.0
                        && d.right >= 420.0
                        && d.bottom >= 230.0),
                    "{what}: the whole video, not {damage:?}"
                );
                for d in &damage {
                    assert!(
                        d.left >= 18.0 && d.top >= 28.0 && d.right <= 422.0 && d.bottom <= 232.0,
                        "{what}: only the video, not {damage:?}"
                    );
                }
            }
            item.close();
        }

        // SAFETY: test app host window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, Ordering},
    };

    use windows::{
        Win32::{
            Foundation::{E_FAIL, E_NOTIMPL, S_FALSE},
            Media::MediaFoundation::{
                IMFMediaEngine_Impl, IMFMediaEngineSrcElements, IMFMediaError, IMFMediaTimeRange,
                MF_MEDIA_ENGINE_CANPLAY, MF_MEDIA_ENGINE_CANPLAY_NOT_SUPPORTED,
                MF_MEDIA_ENGINE_ERR, MF_MEDIA_ENGINE_PRELOAD, MF_MEDIA_ENGINE_PRELOAD_NONE,
                MFVideoNormalizedRect,
            },
        },
        core::{BOOL, Ref},
    };

    type SeekHook = Box<dyn FnOnce(f64)>;

    thread_local! {
        /// Optional one-shot UI-thread hook run inside `FakeEngine::SetCurrentTime`
        /// to simulate COM STA message pumping / re-entrant prop updates.
        static FAKE_ON_SET_CURRENT_TIME: RefCell<Option<SeekHook>> =
            const { RefCell::new(None) };
    }

    struct FakeEngineState {
        paused: AtomicBool,
        ended: AtomicBool,
        seeking: AtomicBool,
        loop_enabled: AtomicBool,
        fail_next_seek: AtomicBool,
        ready_state: AtomicU16,
        duration_bits: AtomicU64,
        current_time_bits: AtomicU64,
        default_playback_rate_bits: AtomicU64,
        playback_rate_bits: AtomicU64,
        fresh_frames: AtomicU32,
        tick_calls: AtomicU32,
        transfer_calls: AtomicU32,
        set_current_time_calls: AtomicU32,
        set_loop_calls: AtomicU32,
        set_loop_true_calls: AtomicU32,
        play_calls: AtomicU32,
        pause_calls: AtomicU32,
        shutdown_calls: AtomicU32,
    }

    impl FakeEngineState {
        fn new(duration: f64) -> Arc<Self> {
            Arc::new(Self {
                paused: AtomicBool::new(true),
                ended: AtomicBool::new(false),
                seeking: AtomicBool::new(false),
                loop_enabled: AtomicBool::new(false),
                fail_next_seek: AtomicBool::new(false),
                ready_state: AtomicU16::new(4),
                duration_bits: AtomicU64::new(duration.to_bits()),
                current_time_bits: AtomicU64::new(0.0f64.to_bits()),
                default_playback_rate_bits: AtomicU64::new(1.0f64.to_bits()),
                playback_rate_bits: AtomicU64::new(1.0f64.to_bits()),
                fresh_frames: AtomicU32::new(0),
                tick_calls: AtomicU32::new(0),
                transfer_calls: AtomicU32::new(0),
                set_current_time_calls: AtomicU32::new(0),
                set_loop_calls: AtomicU32::new(0),
                set_loop_true_calls: AtomicU32::new(0),
                play_calls: AtomicU32::new(0),
                pause_calls: AtomicU32::new(0),
                shutdown_calls: AtomicU32::new(0),
            })
        }

        fn duration(&self) -> f64 {
            f64::from_bits(self.duration_bits.load(Ordering::Relaxed))
        }

        fn current_time(&self) -> f64 {
            f64::from_bits(self.current_time_bits.load(Ordering::Relaxed))
        }

        fn default_playback_rate(&self) -> f64 {
            f64::from_bits(self.default_playback_rate_bits.load(Ordering::Relaxed))
        }

        fn playback_rate(&self) -> f64 {
            f64::from_bits(self.playback_rate_bits.load(Ordering::Relaxed))
        }
    }

    #[implement(IMFMediaEngine)]
    struct FakeEngine {
        state: Arc<FakeEngineState>,
    }

    impl IMFMediaEngine_Impl for FakeEngine_Impl {
        fn GetError(&self) -> Result<IMFMediaError> {
            Err(windows::core::Error::from_hresult(E_NOTIMPL))
        }

        fn SetErrorCode(&self, _error: MF_MEDIA_ENGINE_ERR) -> Result<()> {
            Ok(())
        }

        fn SetSourceElements(&self, _psrcelements: Ref<IMFMediaEngineSrcElements>) -> Result<()> {
            Ok(())
        }

        fn SetSource(&self, _purl: &BSTR) -> Result<()> {
            Ok(())
        }

        fn GetCurrentSource(&self) -> Result<BSTR> {
            Ok(BSTR::new())
        }

        fn GetNetworkState(&self) -> u16 {
            0
        }

        fn GetPreload(&self) -> MF_MEDIA_ENGINE_PRELOAD {
            MF_MEDIA_ENGINE_PRELOAD_NONE
        }

        fn SetPreload(&self, _preload: MF_MEDIA_ENGINE_PRELOAD) -> Result<()> {
            Ok(())
        }

        fn GetBuffered(&self) -> Result<IMFMediaTimeRange> {
            Err(windows::core::Error::from_hresult(E_NOTIMPL))
        }

        fn Load(&self) -> Result<()> {
            Ok(())
        }

        fn CanPlayType(&self, _type: &BSTR) -> Result<MF_MEDIA_ENGINE_CANPLAY> {
            Ok(MF_MEDIA_ENGINE_CANPLAY_NOT_SUPPORTED)
        }

        fn GetReadyState(&self) -> u16 {
            self.state.ready_state.load(Ordering::Relaxed)
        }

        fn IsSeeking(&self) -> BOOL {
            self.state.seeking.load(Ordering::Relaxed).into()
        }

        fn GetCurrentTime(&self) -> f64 {
            self.state.current_time()
        }

        fn SetCurrentTime(&self, seektime: f64) -> Result<()> {
            if self.state.fail_next_seek.swap(false, Ordering::Relaxed) {
                return Err(windows::core::Error::from_hresult(E_FAIL));
            }
            self.state
                .current_time_bits
                .store(seektime.to_bits(), Ordering::Relaxed);
            let duration = self.state.duration();
            if duration <= 0.0 || seektime < duration {
                self.state.ended.store(false, Ordering::Relaxed);
            }
            self.state
                .set_current_time_calls
                .fetch_add(1, Ordering::Relaxed);
            if let Some(hook) = FAKE_ON_SET_CURRENT_TIME.with(|slot| slot.borrow_mut().take()) {
                hook(seektime);
            }
            Ok(())
        }

        fn GetStartTime(&self) -> f64 {
            0.0
        }

        fn GetDuration(&self) -> f64 {
            self.state.duration()
        }

        fn IsPaused(&self) -> BOOL {
            self.state.paused.load(Ordering::Relaxed).into()
        }

        fn GetDefaultPlaybackRate(&self) -> f64 {
            self.state.default_playback_rate()
        }

        fn SetDefaultPlaybackRate(&self, rate: f64) -> Result<()> {
            self.state
                .default_playback_rate_bits
                .store(rate.to_bits(), Ordering::Relaxed);
            Ok(())
        }

        fn GetPlaybackRate(&self) -> f64 {
            self.state.playback_rate()
        }

        fn SetPlaybackRate(&self, rate: f64) -> Result<()> {
            self.state
                .playback_rate_bits
                .store(rate.to_bits(), Ordering::Relaxed);
            Ok(())
        }

        fn GetPlayed(&self) -> Result<IMFMediaTimeRange> {
            Err(windows::core::Error::from_hresult(E_NOTIMPL))
        }

        fn GetSeekable(&self) -> Result<IMFMediaTimeRange> {
            Err(windows::core::Error::from_hresult(E_NOTIMPL))
        }

        fn IsEnded(&self) -> BOOL {
            self.state.ended.load(Ordering::Relaxed).into()
        }

        fn GetAutoPlay(&self) -> BOOL {
            false.into()
        }

        fn SetAutoPlay(&self, _autoplay: BOOL) -> Result<()> {
            Ok(())
        }

        fn GetLoop(&self) -> BOOL {
            self.state.loop_enabled.load(Ordering::Relaxed).into()
        }

        fn SetLoop(&self, looping: BOOL) -> Result<()> {
            let enabled = looping.as_bool();
            self.state.loop_enabled.store(enabled, Ordering::Relaxed);
            if enabled {
                // Real `IMFMediaEngine::IsEnded` reports false whenever `SetLoop(true)` is active.
                self.state.ended.store(false, Ordering::Relaxed);
            }
            self.state.set_loop_calls.fetch_add(1, Ordering::Relaxed);
            if enabled {
                self.state
                    .set_loop_true_calls
                    .fetch_add(1, Ordering::Relaxed);
            }
            Ok(())
        }

        fn Play(&self) -> Result<()> {
            self.state.paused.store(false, Ordering::Relaxed);
            self.state.ended.store(false, Ordering::Relaxed);
            let default_rate = self
                .state
                .default_playback_rate_bits
                .load(Ordering::Relaxed);
            self.state
                .playback_rate_bits
                .store(default_rate, Ordering::Relaxed);
            self.state.play_calls.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }

        fn Pause(&self) -> Result<()> {
            self.state.paused.store(true, Ordering::Relaxed);
            self.state.pause_calls.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }

        fn GetMuted(&self) -> BOOL {
            false.into()
        }

        fn SetMuted(&self, _muted: BOOL) -> Result<()> {
            Ok(())
        }

        fn GetVolume(&self) -> f64 {
            1.0
        }

        fn SetVolume(&self, _volume: f64) -> Result<()> {
            Ok(())
        }

        fn HasVideo(&self) -> BOOL {
            true.into()
        }

        fn HasAudio(&self) -> BOOL {
            false.into()
        }

        fn GetNativeVideoSize(&self, cx: *mut u32, cy: *mut u32) -> Result<()> {
            // SAFETY: caller provides valid output pointers or null.
            unsafe {
                if !cx.is_null() {
                    *cx = 4;
                }
                if !cy.is_null() {
                    *cy = 4;
                }
            }
            Ok(())
        }

        fn GetVideoAspectRatio(&self, cx: *mut u32, cy: *mut u32) -> Result<()> {
            // SAFETY: caller provides valid output pointers or null.
            unsafe {
                if !cx.is_null() {
                    *cx = 1;
                }
                if !cy.is_null() {
                    *cy = 1;
                }
            }
            Ok(())
        }

        fn Shutdown(&self) -> Result<()> {
            self.state.shutdown_calls.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }

        fn TransferVideoFrame(
            &self,
            _pdstsurf: Ref<windows::core::IUnknown>,
            _psrc: *const MFVideoNormalizedRect,
            _pdst: *const RECT,
            _pborderclr: *const MFARGB,
        ) -> Result<()> {
            self.state.transfer_calls.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }

        fn OnVideoStreamTick(&self) -> Result<i64> {
            self.state.tick_calls.fetch_add(1, Ordering::Relaxed);
            let mut remaining = self.state.fresh_frames.load(Ordering::Relaxed);
            loop {
                if remaining == 0 {
                    return Err(windows::core::Error::from_hresult(S_FALSE));
                }
                match self.state.fresh_frames.compare_exchange_weak(
                    remaining,
                    remaining - 1,
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => return Ok(1000),
                    Err(actual) => remaining = actual,
                }
            }
        }
    }

    fn install_fake_engine(item: &VideoItem, duration: f64) -> Arc<FakeEngineState> {
        let state = FakeEngineState::new(duration);
        let engine: IMFMediaEngine = FakeEngine {
            state: state.clone(),
        }
        .into();
        *item.engine.borrow_mut() = Some(engine);
        state
    }

    #[test]
    fn paused_seek_starts_frame_pump() {
        let (app, _id, item) = mount_test_video(400.0, 200.0);
        let surface = app.surface();
        item.set(
            surface,
            &VideoProps {
                paused: true,
                ..Default::default()
            },
            None,
        );
        let state = install_fake_engine(&item, 10.0);
        item.seek_frame_transferred.set(true);
        assert!(item.want_frame.get().is_none());
        assert!(!item.pumping.get());

        item.seek(4.5);
        assert_eq!(state.set_current_time_calls.load(Ordering::Relaxed), 1);
        assert_eq!(state.current_time(), 4.5);
        assert!(!item.seek_frame_transferred.get());
        assert!(item.want_frame.get().is_some());
        assert!(item.pumping.get());

        // Polling through the surface frame loop runs OnVideoStreamTick while
        // keeping the frame client armed until a frame arrives or FRAME_WAIT passes.
        surface.tick();
        assert_eq!(state.tick_calls.load(Ordering::Relaxed), 1);
        assert!(item.pumping.get());

        // A failed video does not restart the frame pump on seek.
        item.want_frame.set(None);
        item.pumping.set(false);
        item.status.failed.set(true);
        item.seek(6.0);
        assert!(item.want_frame.get().is_none());
        assert!(!item.pumping.get());

        // MF_MEDIA_ENGINE_EVENT_SEEKING also resets the seek-transfer flag and
        // arms the frame pump.
        item.status.failed.set(false);
        item.seek_frame_transferred.set(true);
        item.notified(
            surface,
            item.serial.get(),
            MF_MEDIA_ENGINE_EVENT_SEEKING.0 as u32,
            0,
            0,
        );
        assert!(!item.seek_frame_transferred.get());
        assert!(item.want_frame.get().is_some());
        assert!(item.pumping.get());

        // close() clears seek_frame_transferred along with want_frame.
        item.seek_frame_transferred.set(true);
        item.close();
        assert!(!item.seek_frame_transferred.get());
        assert!(item.want_frame.get().is_none());

        // SAFETY: test app host window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    #[test]
    fn paused_scrub_starts_frame_pump() {
        let (app, _id, item) = mount_test_video(400.0, 200.0);
        let surface = app.surface();
        item.set(
            surface,
            &VideoProps {
                controls: true,
                paused: true,
                ..Default::default()
            },
            None,
        );
        let state = install_fake_engine(&item, 20.0);
        let (start, end) = bar_layout(400.0, 0.0, 20.0).scrubber.expect("scrubber");
        let pointer = |kind, x| ItemPointer {
            kind,
            x,
            y: 200.0 - BAR / 2.0,
            clicks: 1,
            modifiers: crate::input::Modifiers::default(),
            button: 0,
            pointer: 1,
            touch: false,
            pen: false,
        };

        item.seek_frame_transferred.set(true);
        assert!(item.want_frame.get().is_none());
        assert!(!item.pumping.get());

        let mid = (start + end) / 2.0;
        assert!(item.pointer(&pointer(PointerKind::Down, mid)));
        assert!(item.scrubbing.get());
        assert!((state.current_time() - 10.0).abs() < 1e-3);
        assert!(!item.seek_frame_transferred.get());
        assert!(item.want_frame.get().is_some());
        assert!(item.pumping.get());

        // Dragging further along the scrubber also resets seek_frame_transferred
        // and re-arms the frame pump.
        item.want_frame.set(None);
        item.pumping.set(false);
        item.seek_frame_transferred.set(true);
        let three_quarters = start + (end - start) * 0.75;
        assert!(item.pointer(&pointer(PointerKind::Move, three_quarters)));
        assert!((state.current_time() - 15.0).abs() < 1e-3);
        assert!(!item.seek_frame_transferred.get());
        assert!(item.want_frame.get().is_some());
        assert!(item.pumping.get());

        item.close();
        // SAFETY: test app host window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    #[test]
    fn seeked_clears_want_frame_only_after_seek_frame_transferred() {
        let (app, id, item) = mount_test_video(400.0, 200.0);
        let surface = app.surface();
        let view = surface.view(id).expect("mounted view");
        item.set(
            surface,
            &VideoProps {
                paused: true,
                ..Default::default()
            },
            None,
        );
        let state = install_fake_engine(&item, 10.0);
        let notify = |event: MF_MEDIA_ENGINE_EVENT| {
            item.notified(surface, item.serial.get(), event.0 as u32, 0, 0);
        };

        // Case 1: SEEKED arrives before any seek frame transferred -> keep pumping
        // until a frame transfers and clears want_frame.
        state.seeking.store(false, Ordering::Relaxed);
        item.seek_frame_transferred.set(false);
        item.want_frame.set(None);
        item.pumping.set(false);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert!(item.want_frame.get().is_some());
        assert!(item.pumping.get());

        state.fresh_frames.store(1, Ordering::Relaxed);
        surface.tick();
        assert_eq!(state.transfer_calls.load(Ordering::Relaxed), 1);
        assert!(item.want_frame.get().is_none());
        assert!(!item.seek_frame_transferred.get());
        assert!(!item.pumping.get());

        // Case 2: a frame transfers while IsSeeking() is still true -> record
        // seek_frame_transferred and keep want_frame armed across an early SEEKED.
        item.seek(5.0);
        state.seeking.store(true, Ordering::Relaxed);
        state.fresh_frames.store(1, Ordering::Relaxed);
        surface.tick();
        assert_eq!(state.transfer_calls.load(Ordering::Relaxed), 2);
        assert!(item.seek_frame_transferred.get());
        assert!(item.want_frame.get().is_some());
        assert!(item.pumping.get());

        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert!(item.want_frame.get().is_some());
        assert!(item.seek_frame_transferred.get());

        // Case 3: SEEKED arrives once !IsSeeking() and seek_frame_transferred is true
        // -> run one final OnVideoStreamTick check, transfer & invalidate if S_OK,
        // then clear want_frame so the frame client stops on the next tick.
        state.seeking.store(false, Ordering::Relaxed);
        state.fresh_frames.store(1, Ordering::Relaxed);
        let ticks_before = state.tick_calls.load(Ordering::Relaxed);
        let changes_before = view.changes();
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert_eq!(state.tick_calls.load(Ordering::Relaxed), ticks_before + 1);
        assert_eq!(state.transfer_calls.load(Ordering::Relaxed), 3);
        assert!(view.changes() > changes_before);
        assert!(!item.seek_frame_transferred.get());
        assert!(item.want_frame.get().is_none());

        state.fresh_frames.store(0, Ordering::Relaxed);
        surface.tick();
        assert!(!item.pumping.get());

        item.close();
        // SAFETY: test app host window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    fn mount_end_event_video() -> (Rc<crate::app::AppView>, NodeId, Rc<VideoItem>) {
        let (app, id, item) = mount_test_video(400.0, 200.0);
        let surface = app.surface();
        let mut mask = nsh_core::EventMask::default();
        mask.set(EventKind::End, true);
        surface.apply(&nsh_core::MountBatch {
            items: vec![nsh_core::MountItem::Events { id, events: mask }],
        });
        surface.record_events();
        (app, id, item)
    }

    fn take_end_events(surface: &Surface, id: NodeId) -> usize {
        surface
            .take_events()
            .into_iter()
            .filter(|(node, kind, payload)| {
                *node == id && *kind == EventKind::End && *payload == EventPayload::None
            })
            .count()
    }

    #[test]
    fn repeat_emits_end_and_restarts_each_loop() {
        let (app, id, item) = mount_end_event_video();
        let surface = app.surface();
        let mut props = VideoProps {
            paused: true,
            repeat: true,
            rate: 1.0,
            ..Default::default()
        };
        item.set(surface, &props, None);
        let state = install_fake_engine(&item, 10.0);

        props.paused = false;
        props.rate = 1.5;
        item.set(surface, &props, None);
        assert_eq!(state.set_loop_calls.load(Ordering::Relaxed), 1);
        assert_eq!(state.set_loop_true_calls.load(Ordering::Relaxed), 1);
        assert!(state.loop_enabled.load(Ordering::Relaxed));
        assert_eq!(state.play_calls.load(Ordering::Relaxed), 1);
        assert_eq!(state.default_playback_rate(), 1.5);
        assert_eq!(state.playback_rate(), 1.5);

        for round in 1..=3 {
            // Native `SetLoop(true)` seeks back to 0.0 on Media Foundation's
            // own thread and emits `SEEKING` followed by `SEEKED` without
            // `ENDED` or UI-initiated `SetCurrentTime` / `Play`.
            state
                .current_time_bits
                .store(0.0f64.to_bits(), Ordering::Relaxed);
            item.notified(
                surface,
                item.serial.get(),
                MF_MEDIA_ENGINE_EVENT_SEEKING.0 as u32,
                0,
                0,
            );
            assert_eq!(
                take_end_events(surface, id),
                1,
                "loop {round}: onEnd must fire exactly once on native loop SEEKING"
            );
            item.notified(
                surface,
                item.serial.get(),
                MF_MEDIA_ENGINE_EVENT_SEEKED.0 as u32,
                0,
                0,
            );
            assert_eq!(take_end_events(surface, id), 0);
            assert!(!item.status.ended.get(), "loop {round}: ended stays false");
            assert_eq!(state.set_current_time_calls.load(Ordering::Relaxed), 0);
            assert_eq!(state.play_calls.load(Ordering::Relaxed), 1);
            assert!(!state.paused.load(Ordering::Relaxed));
            assert!(!state.ended.load(Ordering::Relaxed));
            assert_eq!(state.default_playback_rate(), 1.5);
            assert_eq!(state.playback_rate(), 1.5);
            assert!(state.loop_enabled.load(Ordering::Relaxed));
            assert!(item.pumping.get(), "loop {round}: frame pump stays active");
            assert!(item.want_frame.get().is_some());

            // Frame pumping continues smoothly into the new loop.
            state.fresh_frames.store(1, Ordering::Relaxed);
            surface.tick();
            assert_eq!(state.transfer_calls.load(Ordering::Relaxed), round);
            assert!(item.pumping.get());
        }

        item.close();
        // SAFETY: test app host window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    #[test]
    fn non_repeating_end_emits_once_and_marks_ended_without_restarting() {
        let (app, id, item) = mount_end_event_video();
        let surface = app.surface();
        let mut props = VideoProps {
            paused: true,
            repeat: false,
            ..Default::default()
        };
        item.set(surface, &props, None);
        let state = install_fake_engine(&item, 10.0);

        props.paused = false;
        item.set(surface, &props, None);
        assert_eq!(state.play_calls.load(Ordering::Relaxed), 1);
        assert_eq!(state.set_loop_calls.load(Ordering::Relaxed), 1);
        assert_eq!(state.set_loop_true_calls.load(Ordering::Relaxed), 0);
        assert!(!state.loop_enabled.load(Ordering::Relaxed));

        state
            .current_time_bits
            .store(10.0f64.to_bits(), Ordering::Relaxed);
        state.ended.store(true, Ordering::Relaxed);
        item.notified(
            surface,
            item.serial.get(),
            MF_MEDIA_ENGINE_EVENT_ENDED.0 as u32,
            0,
            0,
        );

        assert_eq!(take_end_events(surface, id), 1);
        assert!(item.status.ended.get());
        assert_eq!(state.current_time(), 10.0);
        assert_eq!(state.set_current_time_calls.load(Ordering::Relaxed), 0);
        assert_eq!(state.play_calls.load(Ordering::Relaxed), 1);

        // Duplicate ENDED notifications while already ended emit nothing and
        // never restart playback.
        item.notified(
            surface,
            item.serial.get(),
            MF_MEDIA_ENGINE_EVENT_ENDED.0 as u32,
            0,
            0,
        );
        assert_eq!(take_end_events(surface, id), 0);
        assert!(item.status.ended.get());
        assert_eq!(state.set_current_time_calls.load(Ordering::Relaxed), 0);
        assert_eq!(state.play_calls.load(Ordering::Relaxed), 1);

        item.close();
        // SAFETY: test app host window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    #[test]
    fn scrubbing_to_end_keeps_repeat_video_looping_and_failed_videos_ignore_seeks() {
        let (app, id, item) = mount_end_event_video();
        let surface = app.surface();
        let props = VideoProps {
            controls: true,
            paused: false,
            repeat: true,
            ..Default::default()
        };
        item.set(surface, &props, None);
        let state = install_fake_engine(&item, 10.0);
        item.set(surface, &props, None);
        state.paused.store(false, Ordering::Relaxed);

        let (_, end) = bar_layout(400.0, 0.0, 10.0).scrubber.expect("scrubber");
        let pointer = |kind, x| ItemPointer {
            kind,
            x,
            y: 200.0 - BAR / 2.0,
            clicks: 1,
            modifiers: crate::input::Modifiers::default(),
            button: 0,
            pointer: 1,
            touch: false,
            pen: false,
        };
        let notify = |ev: MF_MEDIA_ENGINE_EVENT| {
            item.notified(surface, item.serial.get(), ev.0 as u32, 0, 0);
        };

        // Dragging the scrubber to the right end (1.0 * duration) and holding
        // it: our scrub seek is ignored by `onEnd`, then Media Foundation's
        // native `SetLoop(true)` wrap fires `onEnd` once while `scrubbing` is
        // still held, and releasing keeps the video playing and looping.
        assert!(item.pointer(&pointer(PointerKind::Down, end)));
        assert!(item.scrubbing.get());
        assert!((state.current_time() - 10.0).abs() < 1e-3);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert_eq!(take_end_events(surface, id), 0);

        // Native loop wrap occurs while the user is still holding the scrubber
        // at the end.
        state
            .current_time_bits
            .store(0.0f64.to_bits(), Ordering::Relaxed);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert_eq!(take_end_events(surface, id), 1);
        assert!(!item.status.ended.get());
        assert!(item.playing());

        assert!(item.pointer(&pointer(PointerKind::Up, end)));
        assert!(!item.scrubbing.get());
        assert!(!item.status.ended.get());
        assert!(item.playing());

        // Subsequent native loops continue reporting `onEnd`.
        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert_eq!(take_end_events(surface, id), 1);

        // Failed videos ignore `seek()`, `SEEKING`, and `ENDED`.
        item.status.failed.set(true);
        let calls_before = state.set_current_time_calls.load(Ordering::Relaxed);
        item.seek(2.0);
        assert_eq!(
            state.set_current_time_calls.load(Ordering::Relaxed),
            calls_before
        );
        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        notify(MF_MEDIA_ENGINE_EVENT_ENDED);
        assert_eq!(take_end_events(surface, id), 0);

        item.close();
        // SAFETY: test app host window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    #[test]
    fn dynamic_repeat_toggles_mid_playback_and_when_already_ended() {
        let (app, id, item) = mount_end_event_video();
        let surface = app.surface();
        let mut props = VideoProps {
            controls: true,
            paused: true,
            repeat: false,
            ..Default::default()
        };
        item.set(surface, &props, None);
        let state = install_fake_engine(&item, 10.0);
        let notify = |ev: MF_MEDIA_ENGINE_EVENT| {
            item.notified(surface, item.serial.get(), ev.0 as u32, 0, 0);
        };
        let notify_native_loop = || {
            state
                .current_time_bits
                .store(0.0f64.to_bits(), Ordering::Relaxed);
            notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
            notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        };
        let notify_non_repeat_end = || {
            state
                .current_time_bits
                .store(10.0f64.to_bits(), Ordering::Relaxed);
            state.ended.store(true, Ordering::Relaxed);
            notify(MF_MEDIA_ENGINE_EVENT_ENDED);
        };

        // Start playing with repeat=false, then enable repeat mid-playback.
        props.paused = false;
        item.set(surface, &props, None);
        assert_eq!(state.play_calls.load(Ordering::Relaxed), 1);
        assert!(!state.loop_enabled.load(Ordering::Relaxed));

        props.repeat = true;
        item.set(surface, &props, None);
        assert!(state.loop_enabled.load(Ordering::Relaxed));
        assert_eq!(state.play_calls.load(Ordering::Relaxed), 1);

        notify_native_loop();
        assert_eq!(take_end_events(surface, id), 1);
        assert!(!item.status.ended.get());
        assert_eq!(state.play_calls.load(Ordering::Relaxed), 1);

        // Disable repeat mid-playback: next end stops without looping.
        props.repeat = false;
        item.set(surface, &props, None);
        assert!(!state.loop_enabled.load(Ordering::Relaxed));

        notify_non_repeat_end();
        assert_eq!(take_end_events(surface, id), 1);
        assert!(item.status.ended.get());
        assert!(!item.playing());

        // Toggling repeat false -> true on an ALREADY ended video must NOT
        // spuriously restart playback (#2427), and `playing()` stays false even
        // though `SetLoop(true)` clears `IMFMediaEngine::IsEnded()`.
        item.want_frame.set(None);
        surface.tick();
        assert!(!item.pumping.get());

        props.repeat = true;
        item.set(surface, &props, None);
        assert!(state.loop_enabled.load(Ordering::Relaxed));
        assert!(!state.ended.load(Ordering::Relaxed));
        assert!(item.status.ended.get());
        assert!(!item.playing());
        assert!(!item.pumping.get());
        assert_eq!(state.set_current_time_calls.load(Ordering::Relaxed), 0);
        assert_eq!(state.play_calls.load(Ordering::Relaxed), 1);
        assert_eq!(take_end_events(surface, id), 0);

        // Seeking resumes the ended video without emitting a false `onEnd` for
        // the user seek, and the next native loop reports `onEnd`.
        item.seek(2.5);
        assert!(!item.status.ended.get());
        assert!(item.playing());
        assert_eq!(state.current_time(), 2.5);
        assert_eq!(state.set_current_time_calls.load(Ordering::Relaxed), 1);
        assert_eq!(state.play_calls.load(Ordering::Relaxed), 2);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert_eq!(take_end_events(surface, id), 0);

        notify_native_loop();
        assert_eq!(take_end_events(surface, id), 1);
        assert!(!item.status.ended.get());

        // Ended with repeat=false -> repeat=true stays ended until paused
        // changes true -> false (rewinding via tracked `set_current_time`).
        props.repeat = false;
        item.set(surface, &props, None);
        notify_non_repeat_end();
        assert_eq!(take_end_events(surface, id), 1);
        assert!(item.status.ended.get());

        props.repeat = true;
        item.set(surface, &props, None);
        assert!(item.status.ended.get());
        assert!(!item.playing());
        assert_eq!(state.play_calls.load(Ordering::Relaxed), 2);

        props.paused = true;
        item.set(surface, &props, None);
        assert!(item.status.ended.get());
        assert_eq!(state.pause_calls.load(Ordering::Relaxed), 1);

        props.paused = false;
        item.set(surface, &props, None);
        assert!(!item.status.ended.get());
        assert_eq!(state.current_time(), 0.0);
        assert_eq!(state.set_current_time_calls.load(Ordering::Relaxed), 2);
        assert_eq!(state.play_calls.load(Ordering::Relaxed), 3);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert_eq!(take_end_events(surface, id), 0);

        notify_native_loop();
        assert_eq!(take_end_events(surface, id), 1);

        // Control-bar Play button on an ended video also tracks its rewind to
        // 0.0 without emitting a false `onEnd`.
        props.repeat = false;
        item.set(surface, &props, None);
        notify_non_repeat_end();
        assert_eq!(take_end_events(surface, id), 1);
        props.repeat = true;
        item.set(surface, &props, None);
        assert!(!item.playing());
        let play_click = ItemPointer {
            kind: PointerKind::Down,
            x: BUTTON / 2.0,
            y: 200.0 - BAR / 2.0,
            clicks: 1,
            modifiers: crate::input::Modifiers::default(),
            button: 0,
            pointer: 1,
            touch: false,
            pen: false,
        };
        assert!(item.pointer(&play_click));
        assert!(!item.status.ended.get());
        assert_eq!(state.current_time(), 0.0);
        assert_eq!(state.set_current_time_calls.load(Ordering::Relaxed), 3);
        assert_eq!(state.play_calls.load(Ordering::Relaxed), 4);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert_eq!(take_end_events(surface, id), 0);
        notify_native_loop();
        assert_eq!(take_end_events(surface, id), 1);

        item.close();
        // SAFETY: test app host window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    #[test]
    fn seek_interactions_across_loop_paused_and_ended_states() {
        let (app, id, item) = mount_end_event_video();
        let surface = app.surface();
        let mut props = VideoProps {
            paused: true,
            repeat: true,
            ..Default::default()
        };
        item.set(surface, &props, None);
        let state = install_fake_engine(&item, 10.0);
        let notify = |ev: MF_MEDIA_ENGINE_EVENT| {
            item.notified(surface, item.serial.get(), ev.0 as u32, 0, 0);
        };

        // Mid-loop seek while playing updates time without extra Play or false
        // `onEnd`, then reaching the end still emits `onEnd` on native loop.
        props.paused = false;
        item.set(surface, &props, None);
        assert_eq!(state.play_calls.load(Ordering::Relaxed), 1);

        item.seek(4.0);
        assert_eq!(state.current_time(), 4.0);
        assert_eq!(state.set_current_time_calls.load(Ordering::Relaxed), 1);
        assert_eq!(state.play_calls.load(Ordering::Relaxed), 1);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert_eq!(take_end_events(surface, id), 0);

        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert_eq!(take_end_events(surface, id), 1);

        // Seek while paused with repeat=true keeps frame pumping (#7867),
        // emits no `onEnd`, and never starts playback.
        props.paused = true;
        item.set(surface, &props, None);
        item.want_frame.set(None);
        surface.tick();
        assert!(!item.pumping.get());

        item.seek(6.0);
        assert_eq!(state.current_time(), 6.0);
        assert_eq!(state.set_current_time_calls.load(Ordering::Relaxed), 2);
        assert_eq!(state.play_calls.load(Ordering::Relaxed), 1);
        assert!(item.want_frame.get().is_some());
        assert!(item.pumping.get());
        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert_eq!(take_end_events(surface, id), 0);

        // Seek after a non-repeating end restarts playback from the seek target.
        props.repeat = false;
        props.paused = false;
        item.set(surface, &props, None);
        assert_eq!(state.play_calls.load(Ordering::Relaxed), 2);

        state
            .current_time_bits
            .store(10.0f64.to_bits(), Ordering::Relaxed);
        state.ended.store(true, Ordering::Relaxed);
        notify(MF_MEDIA_ENGINE_EVENT_ENDED);
        assert_eq!(take_end_events(surface, id), 1);
        assert!(item.status.ended.get());

        item.seek(3.0);
        assert!(!item.status.ended.get());
        assert_eq!(state.current_time(), 3.0);
        assert_eq!(state.set_current_time_calls.load(Ordering::Relaxed), 3);
        assert_eq!(state.play_calls.load(Ordering::Relaxed), 3);
        assert!(item.pumping.get());
        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert_eq!(take_end_events(surface, id), 0);

        item.close();
        // SAFETY: test app host window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    #[test]
    fn source_switch_drops_stale_end_and_resets_loop_state() {
        let (app, id, item) = mount_end_event_video();
        let surface = app.surface();
        let mut props = VideoProps {
            paused: true,
            repeat: true,
            ..Default::default()
        };
        item.set(surface, &props, None);
        if let Some(p) = item.props.borrow_mut().as_mut() {
            p.source = Some("test://clip-a.mp4".into());
        }
        let state_a = install_fake_engine(&item, 10.0);

        props.source = Some("test://clip-a.mp4".into());
        props.paused = false;
        item.set(surface, &props, None);
        let serial_a = item.serial.get();
        assert_eq!(state_a.play_calls.load(Ordering::Relaxed), 1);

        // Start an uncompleted seek on source A before switching sources: its
        // pending tracker state must not leak into source B and swallow B's
        // first loop `onEnd`.
        item.seek(3.0);
        item.status.ended.set(true);
        props.source = None;
        item.set(surface, &props, None);
        let serial_b = item.serial.get();
        assert!(serial_b > serial_a);
        assert_eq!(state_a.pause_calls.load(Ordering::Relaxed), 1);
        assert_eq!(state_a.shutdown_calls.load(Ordering::Relaxed), 1);
        assert!(!item.status.ended.get());

        if let Some(p) = item.props.borrow_mut().as_mut() {
            p.source = Some("test://clip-b.mp4".into());
        }
        let state_b = install_fake_engine(&item, 8.0);
        state_b.paused.store(false, Ordering::Relaxed);

        // Late SEEKING / ENDED from the old source are ignored completely.
        item.notified(
            surface,
            serial_a,
            MF_MEDIA_ENGINE_EVENT_SEEKING.0 as u32,
            0,
            0,
        );
        item.notified(
            surface,
            serial_a,
            MF_MEDIA_ENGINE_EVENT_ENDED.0 as u32,
            0,
            0,
        );
        assert_eq!(take_end_events(surface, id), 0);
        assert_eq!(state_b.set_current_time_calls.load(Ordering::Relaxed), 0);
        assert_eq!(state_b.play_calls.load(Ordering::Relaxed), 0);
        assert!(!item.status.ended.get());

        // First native loop SEEKING on source B emits `onEnd` once.
        item.notified(
            surface,
            serial_b,
            MF_MEDIA_ENGINE_EVENT_SEEKING.0 as u32,
            0,
            0,
        );
        item.notified(
            surface,
            serial_b,
            MF_MEDIA_ENGINE_EVENT_SEEKED.0 as u32,
            0,
            0,
        );
        assert_eq!(take_end_events(surface, id), 1);
        assert!(!item.status.ended.get());

        item.close();
        // SAFETY: test app host window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    fn mount_hosted_video(
        width: f32,
        height: f32,
    ) -> (Rc<crate::app::AppView>, NodeId, Rc<VideoItem>) {
        let app = crate::app::AppView::new(None, Default::default()).unwrap();
        let surface = app.surface();
        surface.resized((width as u32, height as u32), 1.0);
        let id = 2;
        surface.apply(&nsh_core::MountBatch {
            items: vec![
                nsh_core::MountItem::Create {
                    id,
                    kind: nsh_core::ViewKind::Video,
                },
                nsh_core::MountItem::Insert {
                    parent: nsh_core::ROOT_ID,
                    child: id,
                    before: None,
                },
                nsh_core::MountItem::Frame {
                    id,
                    frame: crate::geom::rect(0.0, 0.0, width, height),
                },
            ],
        });
        let item = match surface.native.hosts.borrow().get(&id) {
            Some(super::super::Host::Video(item)) => item.clone(),
            _ => panic!("no hosted video {id}"),
        };
        (app, id, item)
    }

    fn solid_poster(
        width: u32,
        height: u32,
        bgra: [u8; 4],
        scale: f32,
    ) -> crate::image::CanvasBitmap {
        let pixels = bgra.repeat((width * height) as usize);
        crate::image::CanvasBitmap {
            frame: crate::image::Frame::from_bgra(width, height, pixels),
            scale,
            vector: false,
        }
    }

    fn set_and_capture_poster(
        item: &Rc<VideoItem>,
        surface: &Rc<Surface>,
        props: &VideoProps,
    ) -> Option<(String, PosterDone)> {
        let mut captured = None;
        item.set_with_poster_loader(surface, props, None, |_surface, uri, _scale, done| {
            captured = Some((uri.to_owned(), done));
        });
        captured
    }

    fn first_poster_pixel(item: &VideoItem) -> Option<[u8; 4]> {
        item.poster.borrow().as_ref().map(|p| {
            [
                p.frame.data()[0],
                p.frame.data()[1],
                p.frame.data()[2],
                p.frame.data()[3],
            ]
        })
    }

    fn bgr_at(pixels: &[u8], width: usize, x: usize, y: usize) -> [u8; 3] {
        let offset = (y * width + x) * 4;
        [pixels[offset], pixels[offset + 1], pixels[offset + 2]]
    }

    #[test]
    fn poster_race_ignores_late_load_after_newer_poster_on_same_source() {
        let (app, id, item) = mount_hosted_video(200.0, 200.0);
        let surface = app.surface();
        let view = surface.view(id).expect("mounted video view");

        let mut props = VideoProps {
            source: Some("asset:/clip.mp4".into()),
            poster: Some("poster-a.png".into()),
            paused: true,
            ..Default::default()
        };
        let (uri_a, done_a) =
            set_and_capture_poster(&item, surface, &props).expect("poster A load");
        assert_eq!(uri_a, "poster-a.png");
        let serial_a = item.serial.get();
        let poster_serial_a = item.poster_serial.get();

        // Switch poster on the same video source: source serial stays equal,
        // while poster_serial advances to invalidate slow load A.
        props.poster = Some("poster-b.png".into());
        let (uri_b, done_b) =
            set_and_capture_poster(&item, surface, &props).expect("poster B load");
        assert_eq!(uri_b, "poster-b.png");
        assert_eq!(item.serial.get(), serial_a);
        assert!(item.poster_serial.get() > poster_serial_a);

        // Fast load B finishes first and updates the view.
        let _ = surface.take_damage();
        let changes_before_b = view.changes();
        done_b(Ok(solid_poster(64, 32, [255, 0, 0, 255], 1.0)));
        assert_eq!(
            item.poster.borrow().as_ref().map(|p| p.frame.size()),
            Some((64, 32))
        );
        assert_eq!(first_poster_pixel(&item), Some([255, 0, 0, 255]));
        assert!(surface.has_damage());
        assert!(view.changes() > changes_before_b);

        // Slow load A finishes late: B stays active and no redraw is queued.
        let _ = surface.take_damage();
        let changes_before_a = view.changes();
        done_a(Ok(solid_poster(32, 64, [0, 0, 255, 255], 1.0)));
        assert_eq!(
            item.poster.borrow().as_ref().map(|p| p.frame.size()),
            Some((64, 32))
        );
        assert_eq!(first_poster_pixel(&item), Some([255, 0, 0, 255]));
        assert!(!surface.has_damage());
        assert_eq!(view.changes(), changes_before_a);

        // ABA sequence (A1 -> B2 -> A2): only the latest A2 generation is
        // applied; earlier A1 and B2 completions are ignored.
        props.poster = Some("poster-a.png".into());
        let (_, done_a1) = set_and_capture_poster(&item, surface, &props).expect("poster A1 load");
        props.poster = Some("poster-b.png".into());
        let (_, done_b2) = set_and_capture_poster(&item, surface, &props).expect("poster B2 load");
        props.poster = Some("poster-a.png".into());
        let (_, done_a2) = set_and_capture_poster(&item, surface, &props).expect("poster A2 load");
        done_b2(Ok(solid_poster(16, 16, [255, 0, 0, 255], 1.0)));
        done_a1(Ok(solid_poster(24, 24, [0, 0, 255, 255], 1.0)));
        assert!(item.poster.borrow().is_none());
        done_a2(Ok(solid_poster(48, 48, [0, 255, 0, 255], 1.0)));
        assert_eq!(
            item.poster.borrow().as_ref().map(|p| p.frame.size()),
            Some((48, 48))
        );
        assert_eq!(first_poster_pixel(&item), Some([0, 255, 0, 255]));

        item.close();
        // SAFETY: test app host window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    #[test]
    fn own_seeks_coalescing_failed_seeks_and_early_seeks_never_drift_loop_end() {
        let (app, id, item) = mount_end_event_video();
        let surface = app.surface();
        let props = VideoProps {
            paused: false,
            repeat: true,
            ..Default::default()
        };
        item.set(surface, &props, None);
        let state = install_fake_engine(&item, 10.0);
        item.set(surface, &props, None);
        let notify = |ev: MF_MEDIA_ENGINE_EVENT| {
            item.notified(surface, item.serial.get(), ev.0 as u32, 0, 0);
        };

        // 1. Three consecutive seeks in a row, each completing SEEKING/SEEKED.
        for t in [1.0, 4.0, 8.0] {
            item.seek(t);
            notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
            notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        }
        assert_eq!(take_end_events(surface, id), 0);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert_eq!(take_end_events(surface, id), 1);

        // 2. Coalesced burst of synchronous seeks before SEEKING begins -> 1 pair,
        //    plus a coalesced burst while SEEKING is active -> 1 follow-up pair.
        for step in 1..=10 {
            item.seek(step as f64 * 0.5);
        }
        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        for step in 1..=10 {
            item.seek(5.0 + step as f64 * 0.4);
        }
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert_eq!(take_end_events(surface, id), 0);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert_eq!(take_end_events(surface, id), 1);

        // 3. A failed `SetCurrentTime` call rolls back the tracker so the very
        //    next native loop `SEEKING` still emits `onEnd`.
        state.fail_next_seek.store(true, Ordering::Relaxed);
        item.seek(3.5);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert_eq!(take_end_events(surface, id), 1);

        // 4. Two user seeks arriving while a native loop seek is already between
        //    `SEEKING` and `SEEKED` coalesce into one follow-up own seek without
        //    swallowing the next loop's `onEnd`.
        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        assert_eq!(take_end_events(surface, id), 1);
        item.seek(2.0);
        item.seek(6.0);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert_eq!(take_end_events(surface, id), 0);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert_eq!(take_end_events(surface, id), 1);

        // 5. Pre-metadata early seeks (`GetReadyState() == 0`):
        //    - `seek(0.0)` emits no `SEEKING` after `LOADEDMETADATA`;
        //    - `seek(1.5)` then `seek(2.5)` emits one `SEEKING` after `LOADEDMETADATA`;
        //    - `seek(1.5)` then `seek(0.0)` cancels the pending initial seek.
        item.close();
        let state = install_fake_engine(&item, 10.0);
        state.ready_state.store(0, Ordering::Relaxed);
        item.set(surface, &props, None);
        item.seek(0.0);
        notify(MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA);
        state.ready_state.store(4, Ordering::Relaxed);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert_eq!(take_end_events(surface, id), 1);

        item.close();
        let state = install_fake_engine(&item, 10.0);
        state.ready_state.store(0, Ordering::Relaxed);
        item.set(surface, &props, None);
        item.seek(1.5);
        item.seek(2.5);
        notify(MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA);
        state.ready_state.store(4, Ordering::Relaxed);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert_eq!(take_end_events(surface, id), 0);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert_eq!(take_end_events(surface, id), 1);

        item.close();
        let state = install_fake_engine(&item, 10.0);
        state.ready_state.store(0, Ordering::Relaxed);
        item.set(surface, &props, None);
        item.seek(1.5);
        item.seek(0.0);
        notify(MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA);
        state.ready_state.store(4, Ordering::Relaxed);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKING);
        notify(MF_MEDIA_ENGINE_EVENT_SEEKED);
        assert_eq!(take_end_events(surface, id), 1);

        item.close();
        // SAFETY: test app host window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    #[test]
    fn reentrant_mutations_during_own_seek_and_after_loop_end_stay_consistent() {
        let (app, id, item) = mount_end_event_video();
        let surface = app.surface();
        let mut props = VideoProps {
            paused: true,
            repeat: true,
            ..Default::default()
        };
        item.set(surface, &props, None);
        let state = install_fake_engine(&item, 10.0);
        props.paused = false;
        item.set(surface, &props, None);
        assert_eq!(state.play_calls.load(Ordering::Relaxed), 1);

        // 1. Native loop `onEnd` followed by pausing, disabling `repeat`, or
        //    seeking updates the engine cleanly without borrow conflicts.
        item.notified(
            surface,
            item.serial.get(),
            MF_MEDIA_ENGINE_EVENT_SEEKING.0 as u32,
            0,
            0,
        );
        assert_eq!(take_end_events(surface, id), 1);
        props.paused = true;
        item.set(surface, &props, None);
        assert!(state.paused.load(Ordering::Relaxed));
        item.notified(
            surface,
            item.serial.get(),
            MF_MEDIA_ENGINE_EVENT_SEEKED.0 as u32,
            0,
            0,
        );

        props.paused = false;
        item.set(surface, &props, None);
        item.notified(
            surface,
            item.serial.get(),
            MF_MEDIA_ENGINE_EVENT_SEEKING.0 as u32,
            0,
            0,
        );
        assert_eq!(take_end_events(surface, id), 1);
        props.repeat = false;
        item.set(surface, &props, None);
        assert!(!state.loop_enabled.load(Ordering::Relaxed));
        item.notified(
            surface,
            item.serial.get(),
            MF_MEDIA_ENGINE_EVENT_SEEKED.0 as u32,
            0,
            0,
        );

        // 2. Re-entrant prop or source updates during `SetCurrentTime` (e.g.
        //    COM STA message pumping) hold no `RefCell` or `Mutex` across the
        //    COM call and never deadlock or panic.
        props.repeat = true;
        item.set(surface, &props, None);
        {
            let item_hook = item.clone();
            let surface_hook = surface.clone();
            let paused_props = VideoProps {
                paused: true,
                repeat: true,
                ..Default::default()
            };
            FAKE_ON_SET_CURRENT_TIME.with(|slot| {
                *slot.borrow_mut() = Some(Box::new(move |_| {
                    item_hook.set(&surface_hook, &paused_props, None);
                }));
            });
            item.seek(4.0);
            assert!(state.paused.load(Ordering::Relaxed));
            item.notified(
                surface,
                item.serial.get(),
                MF_MEDIA_ENGINE_EVENT_SEEKING.0 as u32,
                0,
                0,
            );
            item.notified(
                surface,
                item.serial.get(),
                MF_MEDIA_ENGINE_EVENT_SEEKED.0 as u32,
                0,
                0,
            );
            assert_eq!(take_end_events(surface, id), 0);
        }

        if let Some(p) = item.props.borrow_mut().as_mut() {
            p.source = Some("test://old.mp4".into());
        }
        let serial_before = item.serial.get();
        {
            let item_hook = item.clone();
            let surface_hook = surface.clone();
            let closed_props = VideoProps {
                source: None,
                paused: false,
                repeat: true,
                ..Default::default()
            };
            FAKE_ON_SET_CURRENT_TIME.with(|slot| {
                *slot.borrow_mut() = Some(Box::new(move |_| {
                    item_hook.set(&surface_hook, &closed_props, None);
                }));
            });
            item.seek(5.0);
            assert!(item.serial.get() > serial_before);
            assert_eq!(state.shutdown_calls.load(Ordering::Relaxed), 1);
        }

        item.close();
        // SAFETY: test app host window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    #[test]
    fn poster_clear_ignores_late_load_and_invalidates_active_poster() {
        let (app, id, item) = mount_hosted_video(200.0, 200.0);
        let surface = app.surface();
        let view = surface.view(id).expect("mounted video view");
        view.state_mut().style.background_color = Color::rgba(0, 0, 0, 255);
        let mut harness = crate::render::TestFrameHarness::new((200, 200), 1.0).unwrap();

        // 1. Slow load A followed by clearing poster to None on the same source.
        let mut props = VideoProps {
            source: Some("asset:/clip.mp4".into()),
            poster: Some("poster-a.png".into()),
            paused: true,
            ..Default::default()
        };
        let (_, done_a) = set_and_capture_poster(&item, surface, &props).expect("poster A load");
        let serial_a = item.serial.get();

        props.poster = None;
        assert!(set_and_capture_poster(&item, surface, &props).is_none());
        assert_eq!(item.serial.get(), serial_a);
        assert!(item.poster.borrow().is_none());

        let _ = surface.take_damage();
        let changes_before = view.changes();
        done_a(Ok(solid_poster(80, 80, [0, 0, 255, 255], 1.0)));
        assert!(item.poster.borrow().is_none());
        assert!(!surface.has_damage());
        assert_eq!(view.changes(), changes_before);

        // 2. Clearing an already-shown poster marks the view changed/damaged
        //    and repaints the cleared background cleanly.
        props.poster = Some("poster-active.png".into());
        let (_, done_active) =
            set_and_capture_poster(&item, surface, &props).expect("active poster load");
        done_active(Ok(solid_poster(80, 80, [0, 0, 255, 255], 1.0)));
        harness.draw_whole(surface).unwrap();
        let shown = harness.read_all().unwrap();
        assert_eq!(bgr_at(&shown, 200, 100, 100), [0, 0, 255]);

        // Clearing directly via show_poster_with invalidates the view without
        // relying on VideoItem::set's trailing self.changed(surface).
        let changes_before = view.changes();
        item.show_poster_with(surface, None, |_, _, _, _| {
            panic!("clearing poster must not start a load");
        });
        assert!(item.poster.borrow().is_none());
        assert!(surface.has_damage());
        assert!(view.changes() > changes_before);
        let (drawn_px, _) = harness.draw_partial(surface).unwrap();
        assert!(drawn_px > 0);
        let cleared = harness.read_all().unwrap();
        assert_eq!(bgr_at(&cleared, 200, 100, 100), [0, 0, 0]);

        // Clearing through VideoItem::set(poster: None) likewise repaints away
        // the active poster.
        props.poster = Some("poster-active-2.png".into());
        let (_, done_active_2) =
            set_and_capture_poster(&item, surface, &props).expect("second active poster load");
        done_active_2(Ok(solid_poster(80, 80, [0, 0, 255, 255], 1.0)));
        let _ = harness.draw_partial(surface).unwrap();
        let shown_2 = harness.read_all().unwrap();
        assert_eq!(bgr_at(&shown_2, 200, 100, 100), [0, 0, 255]);

        let changes_before = view.changes();
        props.poster = None;
        assert!(set_and_capture_poster(&item, surface, &props).is_none());
        assert!(item.poster.borrow().is_none());
        assert!(surface.has_damage());
        assert!(view.changes() > changes_before);
        let (drawn_px, _) = harness.draw_partial(surface).unwrap();
        assert!(drawn_px > 0);
        let cleared_2 = harness.read_all().unwrap();
        assert_eq!(bgr_at(&cleared_2, 200, 100, 100), [0, 0, 0]);

        item.close();
        // SAFETY: test app host window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    #[test]
    fn poster_race_ignores_late_load_after_source_switch_and_close() {
        let (app, id, item) = mount_hosted_video(200.0, 200.0);
        let surface = app.surface();
        let view = surface.view(id).expect("mounted video view");

        let mut props = VideoProps {
            source: Some("asset:/v1.mp4".into()),
            poster: Some("poster.png".into()),
            paused: true,
            ..Default::default()
        };
        let (_, done_v1) = set_and_capture_poster(&item, surface, &props).expect("v1 poster load");

        // Switch video source (even with the same poster URI).
        props.source = Some("asset:/v2.mp4".into());
        let (_, done_v2) = set_and_capture_poster(&item, surface, &props).expect("v2 poster load");

        let _ = surface.take_damage();
        let changes_before = view.changes();
        done_v1(Ok(solid_poster(100, 50, [0, 0, 255, 255], 1.0)));
        assert!(item.poster.borrow().is_none());
        assert!(!surface.has_damage());
        assert_eq!(view.changes(), changes_before);

        done_v2(Ok(solid_poster(50, 100, [255, 0, 0, 255], 1.0)));
        assert_eq!(
            item.poster.borrow().as_ref().map(|p| p.frame.size()),
            Some((50, 100))
        );

        // close() keeps an already-shown poster for removal animations, while
        // open() drops the previous source's poster.
        item.close();
        assert_eq!(
            item.poster.borrow().as_ref().map(|p| p.frame.size()),
            Some((50, 100))
        );
        item.open(surface, Some("asset:/v3.mp4"), None);
        assert!(item.poster.borrow().is_none());

        // An in-flight poster load invalidated by close() is ignored.
        let mut captured = None;
        item.show_poster_with(surface, Some("poster-v3.png"), |_, _, _, done| {
            captured = Some(done);
        });
        let done_v3 = captured.expect("v3 poster load");
        item.close();
        let _ = surface.take_damage();
        let changes_before = view.changes();
        done_v3(Ok(solid_poster(64, 64, [0, 255, 0, 255], 1.0)));
        assert!(item.poster.borrow().is_none());
        assert!(!surface.has_damage());
        assert_eq!(view.changes(), changes_before);

        // SAFETY: test app host window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    #[test]
    fn poster_cleared_and_late_load_ignored_after_first_frame() {
        let (app, id, item) = mount_hosted_video(200.0, 200.0);
        let surface = app.surface();
        let view = surface.view(id).expect("mounted video view");

        // 1. FIRSTFRAMEREADY clears an active poster and invalidates the view.
        let props = VideoProps {
            poster: Some("poster-a.png".into()),
            paused: true,
            ..Default::default()
        };
        let (_, done_a) = set_and_capture_poster(&item, surface, &props).expect("poster A load");
        let _ = install_fake_engine(&item, 10.0);
        done_a(Ok(solid_poster(80, 40, [0, 0, 255, 255], 1.0)));
        assert!(item.poster.borrow().is_some());

        let _ = surface.take_damage();
        let changes_before = view.changes();
        item.notified(
            surface,
            item.serial.get(),
            MF_MEDIA_ENGINE_EVENT_FIRSTFRAMEREADY.0 as u32,
            0,
            0,
        );
        assert!(item.poster.borrow().is_none());
        assert!(item.status.first_frame.get());
        assert!(surface.has_damage());
        assert!(view.changes() > changes_before);

        // 2. A slow in-flight poster load completing after FIRSTFRAMEREADY is
        //    ignored, and requesting another poster afterwards starts no load.
        item.open(surface, None, None);
        let _ = install_fake_engine(&item, 10.0);
        let mut captured = None;
        item.show_poster_with(surface, Some("slow-before-first.png"), |_, _, _, done| {
            captured = Some(done);
        });
        let done_slow = captured.expect("slow poster load");
        item.notified(
            surface,
            item.serial.get(),
            MF_MEDIA_ENGINE_EVENT_FIRSTFRAMEREADY.0 as u32,
            0,
            0,
        );
        let _ = surface.take_damage();
        let changes_before = view.changes();
        done_slow(Ok(solid_poster(80, 40, [0, 0, 255, 255], 1.0)));
        assert!(item.poster.borrow().is_none());
        assert!(!surface.has_damage());
        assert_eq!(view.changes(), changes_before);
        item.show_poster_with(surface, Some("after-first.png"), |_, _, _, _| {
            panic!("must not start poster load after first frame");
        });

        // 3. A transferred video frame clears any active poster and rejects a
        //    late in-flight poster load even without FIRSTFRAMEREADY.
        item.open(surface, None, None);
        let state = install_fake_engine(&item, 10.0);
        let mut captured = None;
        item.show_poster_with(
            surface,
            Some("slow-before-transfer.png"),
            |_, _, _, done| {
                captured = Some(done);
            },
        );
        let done_before_transfer = captured.expect("pre-transfer poster load");
        *item.poster.borrow_mut() = Some(solid_poster(40, 40, [0, 255, 0, 255], 1.0));
        state.fresh_frames.store(1, Ordering::Relaxed);
        let _ = item.tick(surface, 0.0);
        assert_eq!(state.transfer_calls.load(Ordering::Relaxed), 1);
        assert!(item.frame.borrow().as_ref().is_some_and(|f| f.filled));
        assert!(item.poster.borrow().is_none());

        let _ = surface.take_damage();
        let changes_before = view.changes();
        done_before_transfer(Ok(solid_poster(80, 40, [0, 0, 255, 255], 1.0)));
        assert!(item.poster.borrow().is_none());
        assert!(!surface.has_damage());
        assert_eq!(view.changes(), changes_before);

        // 4. LOADEDMETADATA alone (no first frame yet, e.g. audio-only media or
        //    slow network decode) keeps accepting in-flight posters and poster
        //    updates until FIRSTFRAMEREADY arrives.
        item.open(surface, None, None);
        let _ = install_fake_engine(&item, 10.0);
        let mut captured = None;
        item.show_poster_with(surface, Some("slow-before-loaded.png"), |_, _, _, done| {
            captured = Some(done);
        });
        let done_before_loaded = captured.expect("pre-loaded poster load");
        item.notified(
            surface,
            item.serial.get(),
            MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA.0 as u32,
            0,
            0,
        );
        assert!(item.status.loaded.get());
        assert!(!item.status.first_frame.get());
        let _ = surface.take_damage();
        let changes_before = view.changes();
        done_before_loaded(Ok(solid_poster(80, 40, [0, 0, 255, 255], 1.0)));
        assert_eq!(
            item.poster.borrow().as_ref().map(|p| p.frame.size()),
            Some((80, 40))
        );
        assert!(surface.has_damage());
        assert!(view.changes() > changes_before);

        // Changing poster between LOADEDMETADATA and FIRSTFRAMEREADY works and
        // still ignores stale loads.
        let mut captured_mid_a = None;
        item.show_poster_with(surface, Some("mid-a.png"), |_, _, _, done| {
            captured_mid_a = Some(done);
        });
        let done_mid_a = captured_mid_a.expect("mid-a poster load");
        let mut captured_mid_b = None;
        item.show_poster_with(surface, Some("mid-b.png"), |_, _, _, done| {
            captured_mid_b = Some(done);
        });
        let done_mid_b = captured_mid_b.expect("mid-b poster load");
        done_mid_b(Ok(solid_poster(40, 80, [255, 0, 0, 255], 1.0)));
        assert_eq!(
            item.poster.borrow().as_ref().map(|p| p.frame.size()),
            Some((40, 80))
        );
        done_mid_a(Ok(solid_poster(80, 40, [0, 255, 0, 255], 1.0)));
        assert_eq!(
            item.poster.borrow().as_ref().map(|p| p.frame.size()),
            Some((40, 80))
        );

        // Once FIRSTFRAMEREADY arrives afterwards, the poster is cleared.
        item.notified(
            surface,
            item.serial.get(),
            MF_MEDIA_ENGINE_EVENT_FIRSTFRAMEREADY.0 as u32,
            0,
            0,
        );
        assert!(item.poster.borrow().is_none());

        item.close();
        // SAFETY: test app host window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }

    #[test]
    fn switching_posters_updates_aspect_ratio_resize_mode_and_draw_output() {
        let (app, id, item) = mount_hosted_video(200.0, 200.0);
        let surface = app.surface();
        let view = surface.view(id).expect("mounted video view");
        view.state_mut().style.background_color = Color::rgba(0, 0, 0, 255);
        let mut harness = crate::render::TestFrameHarness::new((200, 200), 1.0).unwrap();
        harness.draw_whole(surface).unwrap();

        // 1. Landscape poster (2:1) under Contain occupies y in [50, 150).
        let mut props = VideoProps {
            source: Some("asset:/clip.mp4".into()),
            poster: Some("landscape.png".into()),
            resize_mode: ResizeMode::Contain,
            paused: true,
            ..Default::default()
        };
        let (_, done_landscape) =
            set_and_capture_poster(&item, surface, &props).expect("landscape poster load");
        done_landscape(Ok(solid_poster(160, 80, [0, 0, 255, 255], 1.0)));
        {
            let poster = item.poster.borrow();
            let poster = poster.as_ref().expect("landscape poster stored");
            assert_eq!(poster.frame.size(), (160, 80));
            assert_eq!(
                poster_rect(poster, item.resize_mode(), (200.0, 200.0)),
                (0.0, 50.0, 200.0, 100.0)
            );
        }
        assert!(surface.has_damage());
        let (drawn_px, _) = harness.draw_partial(surface).unwrap();
        assert!(drawn_px > 0);
        let landscape = harness.read_all().unwrap();
        assert_eq!(bgr_at(&landscape, 200, 10, 100), [0, 0, 255]);
        assert_eq!(bgr_at(&landscape, 200, 100, 10), [0, 0, 0]);
        assert_eq!(bgr_at(&landscape, 200, 100, 190), [0, 0, 0]);

        // 2. Switch to portrait poster (1:2) under Contain: occupies x in [50, 150)
        //    and clears the old landscape overhang.
        props.poster = Some("portrait.png".into());
        let (_, done_portrait) =
            set_and_capture_poster(&item, surface, &props).expect("portrait poster load");
        done_portrait(Ok(solid_poster(80, 160, [255, 0, 0, 255], 1.0)));
        {
            let poster = item.poster.borrow();
            let poster = poster.as_ref().expect("portrait poster stored");
            assert_eq!(poster.frame.size(), (80, 160));
            assert_eq!(
                poster_rect(poster, item.resize_mode(), (200.0, 200.0)),
                (50.0, 0.0, 100.0, 200.0)
            );
        }
        assert!(surface.has_damage());
        let (drawn_px, _) = harness.draw_partial(surface).unwrap();
        assert!(drawn_px > 0);
        let portrait = harness.read_all().unwrap();
        assert_eq!(bgr_at(&portrait, 200, 100, 10), [255, 0, 0]);
        assert_eq!(bgr_at(&portrait, 200, 100, 190), [255, 0, 0]);
        assert_eq!(bgr_at(&portrait, 200, 10, 100), [0, 0, 0]);
        assert_eq!(bgr_at(&portrait, 200, 190, 100), [0, 0, 0]);

        // 3. Changing resize_mode to Cover reuses the active poster without
        //    reloading and fills the full 200x200 box.
        props.resize_mode = ResizeMode::Cover;
        assert!(set_and_capture_poster(&item, surface, &props).is_none());
        {
            let poster = item.poster.borrow();
            let poster = poster.as_ref().expect("portrait poster still stored");
            assert_eq!(
                poster_rect(poster, item.resize_mode(), (200.0, 200.0)),
                (0.0, -100.0, 200.0, 400.0)
            );
        }
        assert!(surface.has_damage());
        let (drawn_px, _) = harness.draw_partial(surface).unwrap();
        assert!(drawn_px > 0);
        let covered = harness.read_all().unwrap();
        assert_eq!(bgr_at(&covered, 200, 10, 100), [255, 0, 0]);
        assert_eq!(bgr_at(&covered, 200, 190, 100), [255, 0, 0]);
        assert_eq!(bgr_at(&covered, 200, 100, 10), [255, 0, 0]);

        // 4. Scaled poster (e.g. 2x rasterized SVG) preserves logical point
        //    dimensions under Center.
        props.poster = Some("scaled-vector.svg".into());
        props.resize_mode = ResizeMode::Center;
        let (_, done_scaled) =
            set_and_capture_poster(&item, surface, &props).expect("scaled poster load");
        done_scaled(Ok(solid_poster(160, 80, [0, 255, 0, 255], 2.0)));
        {
            let poster = item.poster.borrow();
            let poster = poster.as_ref().expect("scaled poster stored");
            assert_eq!(poster.frame.size(), (160, 80));
            assert_eq!(
                poster_rect(poster, item.resize_mode(), (200.0, 200.0)),
                (60.0, 80.0, 80.0, 40.0)
            );
        }
        let (drawn_px, _) = harness.draw_partial(surface).unwrap();
        assert!(drawn_px > 0);
        let centered = harness.read_all().unwrap();
        assert_eq!(bgr_at(&centered, 200, 100, 100), [0, 255, 0]);
        assert_eq!(bgr_at(&centered, 200, 50, 100), [0, 0, 0]);
        assert_eq!(bgr_at(&centered, 200, 100, 70), [0, 0, 0]);

        item.close();
        // SAFETY: test app host window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(app.hwnd()) };
    }
}
