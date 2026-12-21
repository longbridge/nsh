//! `Microphone` (feature `microphone`): the microphone's audio, as raw PCM
//! frames with their level. For an app that streams what the user says to
//! its own transcription service, records it, or draws a live input level
//! meter: `Speech` turns the microphone into text and never hands out
//! audio.
//!
//! A capture starts with a [`CaptureRequest`] ([`capture`]; TS:
//! `Microphone.start`): the rate, the channels, the sample format and the
//! frame length the app wants (16 kHz mono 16-bit PCM in 20 ms frames by
//! default, what speech services take). The platform asks for the
//! microphone (the system's prompt, once), records at the device's own
//! rate, and the module converts what it records to the request
//! ([`convert`]): mixed to its channels, resampled to its rate, cut into
//! frames of its length. It reports [`CaptureEvent`]s:
//! [`CaptureEvent::Start`] once the microphone is on, a
//! [`CaptureEvent::Frame`] for each frame with its PCM bytes and level, and
//! one [`CaptureEvent::End`] (with a [`CaptureError`] when it failed),
//! after which nothing comes. Stopping a capture reports what was recorded
//! of the last frame as a shorter frame, then the end; aborting it ends it
//! at once and drops that. One capture runs at a time in the process,
//! whichever surface started it: the microphone is one, so starting
//! another ends the one running. A capture its own engine replaces ends
//! without an error (the app started another); one another engine (another
//! app or `AppView`) displaces ends with [`CaptureError::AudioCapture`].
//!
//! The `microphone` capability guards it when the app declares
//! capabilities: `Microphone.start` throws `ERR_ACCESS_DENIED` without it
//! (checked against the calling VM's grant), and a capture Rust code starts
//! in an app without it ends at once with [`CaptureError::NotAllowed`]
//! (checked against the engine's, [`nsh_core::element::access`]), leaving
//! the capture running alone. Rust code that runs on no engine's thread is
//! trusted and not checked. `Microphone.available()` tells the platform
//! only, so it needs none.
//!
//! # Platforms
//!
//! Each platform records with its own capture API, the one its vendor
//! documents for raw microphone input, through the bindings NSH already
//! uses there: `apple.rs` (macOS and iOS: an `AVAudioEngine` input tap; on
//! iOS the shared `AVAudioSession` set to record, whose interruptions and
//! route changes end the capture with [`CaptureError::AudioCapture`]),
//! `android.rs` (`android.media.AudioRecord` with the
//! `VOICE_RECOGNITION` source, read on a thread of its own), `wasapi.rs`
//! (Windows: WASAPI's shared-mode capture client on the default capture
//! device, event-driven, on a thread of its own), `web.rs` (the browser's
//! `getUserMedia` into an `AudioWorklet`, through wasm-bindgen). None of
//! the module's code runs on a platform's real-time audio thread: each
//! hands over its buffers on a thread that may wait (the tap's, the
//! reading thread, the WASAPI thread, the page's), where they are
//! converted, so the device's own deadline never waits on the app. The file
//! follows the target OS, so GPUI on macOS and Windows captures with the
//! platform too. Elsewhere nothing captures: [`available`] is false and a
//! capture ends at once with [`CaptureError::Unavailable`]. That is Linux
//! (GTK or GPUI), headless runs without the fake, and the terminal host
//! (the TUI) on every OS: an engine whose idiom is
//! [`Idiom::Terminal`](nsh_core::platform::Idiom::Terminal) runs no
//! platform capture, whose prompts a terminal does not have. A platform's
//! file gives two functions, which this module calls:
//!
//! ```ignore
//! /// Whether the platform has a microphone to capture now (TS:
//! /// `Microphone.available()`), without asking the user anything. In a
//! /// task, on any thread.
//! pub(super) async fn available() -> bool;
//!
//! /// Starts capturing for the request of `events`, reporting to it (from
//! /// any thread) until its end; what controls it. Called on the engine's
//! /// thread: the platform takes the capture to its own thread and never
//! /// blocks the caller. A platform that cannot capture now ends `events`
//! /// with `Unavailable`; a user who refuses, with `NotAllowed`.
//! pub(super) fn start(events: CaptureSink) -> Box<dyn CaptureControl>;
//! ```
//!
//! The module owns everything else: the one capture running, the format
//! conversion, the capability, the JS face. A new platform is one more
//! file and one more `cfg` line below.
//!
//! An embedding app captures its own way with a [`MicrophoneBackend`]
//! ([`set_backend`]): it runs every capture, and the platform's is never
//! used. Headless runs (`nsh test`) use the module's fake microphone, which
//! the test records into through `nsh/test`'s
//! `app.fake("nsh-extra/microphone", method, args)`: the module gives it as
//! the fake `"nsh-extra/microphone"` ([`nsh_core::fake`]); its methods are
//! documented in `fake.rs`.
//!
//! The packaged app needs the microphone's usage description on iOS and
//! macOS (and the audio input entitlement under macOS' hardened runtime),
//! `RECORD_AUDIO` on Android: `nsh` adds them from this crate's
//! `[package.metadata.nsh.features.microphone]` when the feature is on. A
//! Windows app as `nsh package` makes it needs nothing declared; the
//! user's microphone privacy setting decides. On the web the browser asks
//! for the microphone itself, in a secure context; `nsh` ships the
//! wasm-bindgen glue the module calls the browser through.

// Their error mapping is tested on every target.
#[cfg(any(target_os = "android", test))]
mod android;
#[cfg(any(target_os = "macos", target_os = "ios"))]
mod apple;
mod convert;
pub(crate) mod fake;
#[cfg(any(target_os = "windows", test))]
mod wasapi;
#[cfg(any(target_arch = "wasm32", test))]
mod web;

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::{Rc, Weak},
    sync::{
        Arc, Mutex, MutexGuard, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    task::{Poll, Waker},
};

use nsh_core::{
    element::{Cleanup, JsHost, JsIn, JsOwned, PropError, Ret, TsTypes, codes},
    prelude::*,
};

#[cfg(target_os = "android")]
use self::android as platform;
#[cfg(any(target_os = "macos", target_os = "ios"))]
use self::apple as platform;
use self::convert::Converter;
pub(crate) use self::fake::FakeMicrophone;
#[cfg(not(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "android",
    target_os = "windows",
    target_arch = "wasm32"
)))]
use self::none as platform;
#[cfg(target_os = "windows")]
use self::wasapi as platform;
#[cfg(target_arch = "wasm32")]
use self::web as platform;

/// How the samples of a frame are encoded, little-endian and interleaved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum SampleFormat {
    /// Signed 16-bit integers (`i16`), what speech services take.
    #[default]
    I16,
    /// 32-bit floats (`f32`) in `-1.0..=1.0`.
    F32,
}

impl SampleFormat {
    /// The bytes of one sample.
    pub fn bytes(self) -> usize {
        match self {
            SampleFormat::I16 => 2,
            SampleFormat::F32 => 4,
        }
    }

    /// Its name, as JS gets it (`i16`).
    pub fn as_str(self) -> &'static str {
        match self {
            SampleFormat::I16 => "i16",
            SampleFormat::F32 => "f32",
        }
    }
}

/// What the app asked a capture for. Whatever the device records, frames
/// come in this format.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CaptureRequest {
    /// Samples per second of each channel, 8000 to 48000.
    pub sample_rate: u32,
    /// Channels, 1 (mono) or 2 (stereo); interleaved. A mono microphone
    /// gives the same samples to both.
    pub channels: u16,
    /// How the samples are encoded.
    pub format: SampleFormat,
    /// The length of a frame in milliseconds, 10 to 1000: how much audio
    /// each [`CaptureEvent::Frame`] carries (the last one of a stopped
    /// capture may carry less).
    pub frame_ms: u32,
}

impl Default for CaptureRequest {
    /// 16 kHz mono 16-bit PCM in 20 ms frames.
    fn default() -> Self {
        Self {
            sample_rate: 16_000,
            channels: 1,
            format: SampleFormat::I16,
            frame_ms: 20,
        }
    }
}

impl CaptureRequest {
    /// The sample rates a request may ask for.
    pub const SAMPLE_RATES: std::ops::RangeInclusive<u32> = 8_000..=48_000;
    /// The frame lengths a request may ask for, in milliseconds.
    pub const FRAME_MS: std::ops::RangeInclusive<u32> = 10..=1_000;

    /// Why the request cannot be captured, if it cannot.
    pub fn check(&self) -> Result<(), String> {
        if !Self::SAMPLE_RATES.contains(&self.sample_rate) {
            return Err(format!(
                "`sampleRate` must be from 8000 to 48000, not {}",
                self.sample_rate
            ));
        }
        if !(1..=2).contains(&self.channels) {
            return Err(format!("`channels` must be 1 or 2, not {}", self.channels));
        }
        if !Self::FRAME_MS.contains(&self.frame_ms) {
            return Err(format!(
                "`frameMs` must be from 10 to 1000, not {}",
                self.frame_ms
            ));
        }
        Ok(())
    }

    /// The bytes of a whole frame.
    pub fn frame_bytes(&self) -> usize {
        let frames = (u64::from(self.sample_rate) * u64::from(self.frame_ms) / 1000).max(1);
        frames as usize * usize::from(self.channels) * self.format.bytes()
    }
}

/// What a capture reports, in this order: [`Self::Start`], any number of
/// [`Self::Frame`]s, one [`Self::End`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum CaptureEvent {
    /// The microphone is on (the user granted it).
    Start,
    /// A frame of audio, in the request's format.
    Frame {
        /// The samples, interleaved, little-endian: a whole frame's
        /// ([`CaptureRequest::frame_bytes`]), or less for the last one of a
        /// stopped capture.
        pcm: Vec<u8>,
        /// Its level: the root mean square of its samples, `0.0` (silence)
        /// to `1.0` (full scale). A meter usually shows it in decibels
        /// (`20 * log10(level)`).
        level: f32,
    },
    /// The capture ended: stopped, aborted, ended by the system or failed.
    End {
        /// Why it failed; `None` when it did not.
        error: Option<CaptureError>,
    },
}

/// Why a capture failed (TS: the `end` event's `error`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CaptureError {
    /// The user, the system or the app's capabilities do not allow the
    /// microphone (`not-allowed`).
    NotAllowed,
    /// The microphone could not be used, or stopped being usable: none is
    /// there, another app holds it, an interruption or a device change
    /// (`audio-capture`).
    AudioCapture,
    /// The platform captures no audio, or not now (`unavailable`).
    Unavailable,
    /// The capture failed for another reason (`failed`).
    Failed,
}

impl CaptureError {
    /// Every error, in declaration order (a slice: more may come).
    pub const ALL: &'static [CaptureError] = &[
        CaptureError::NotAllowed,
        CaptureError::AudioCapture,
        CaptureError::Unavailable,
        CaptureError::Failed,
    ];

    /// Its name, as JS gets it (`not-allowed`).
    pub fn as_str(self) -> &'static str {
        match self {
            CaptureError::NotAllowed => "not-allowed",
            CaptureError::AudioCapture => "audio-capture",
            CaptureError::Unavailable => "unavailable",
            CaptureError::Failed => "failed",
        }
    }

    /// The error named `name` ([`Self::as_str`]).
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|e| e.as_str() == name)
    }
}

impl std::fmt::Display for CaptureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How much audio waits for an app that does not take its frames, in
/// milliseconds: past it the oldest frames are dropped, so a stalled app
/// does not grow without bound.
const MAX_QUEUED_MS: u32 = 10_000;

/// Where a capture's events go: the app, from any thread. After
/// [`CaptureEvent::End`] it takes nothing more.
#[derive(Clone)]
pub struct CaptureSink {
    channel: Arc<Mutex<Channel>>,
    request: Arc<CaptureRequest>,
}

struct Channel {
    events: VecDeque<CaptureEvent>,
    waker: Option<Waker>,
    ended: bool,
    /// Frames queued at most ([`MAX_QUEUED_MS`]).
    max_frames: usize,
    /// Frames dropped for an app that did not take them.
    dropped: u64,
}

impl std::fmt::Debug for CaptureSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CaptureSink")
            .field("request", &*self.request)
            .field("ended", &self.is_ended())
            .finish()
    }
}

impl CaptureSink {
    fn channel(&self) -> MutexGuard<'_, Channel> {
        self.channel.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What the app asked for: the format of the frames it takes.
    pub fn request(&self) -> &CaptureRequest {
        &self.request
    }

    /// Reports `event`; `false` (and nothing reported) once the capture
    /// ended. A [`CaptureEvent::End`] ends it.
    pub fn send(&self, event: CaptureEvent) -> bool {
        let waker = {
            let mut channel = self.channel();
            if channel.ended {
                return false;
            }
            channel.ended = matches!(event, CaptureEvent::End { .. });
            if matches!(event, CaptureEvent::Frame { .. }) {
                let frames = channel
                    .events
                    .iter()
                    .filter(|e| matches!(e, CaptureEvent::Frame { .. }))
                    .count();
                if frames >= channel.max_frames {
                    // The oldest frame goes: the app hears the latest audio
                    // once it catches up.
                    if let Some(oldest) = channel
                        .events
                        .iter()
                        .position(|e| matches!(e, CaptureEvent::Frame { .. }))
                    {
                        channel.events.remove(oldest);
                    }
                    if channel.dropped == 0 {
                        log::warn!(
                            "microphone: the app does not take its frames; the oldest are dropped"
                        );
                    }
                    channel.dropped += 1;
                }
            }
            channel.events.push_back(event);
            channel.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
        true
    }

    /// Reports that the microphone is on ([`CaptureEvent::Start`]).
    pub fn start(&self) -> bool {
        self.send(CaptureEvent::Start)
    }

    /// Reports a frame already in the request's format
    /// ([`CaptureEvent::Frame`]); [`Self::writer`] makes them from the
    /// device's audio.
    pub fn frame(&self, pcm: Vec<u8>, level: f32) -> bool {
        self.send(CaptureEvent::Frame { pcm, level })
    }

    /// Ends the capture ([`CaptureEvent::End`]), with `error` when it
    /// failed.
    pub fn end(&self, error: Option<CaptureError>) -> bool {
        self.send(CaptureEvent::End { error })
    }

    /// Whether the capture ended: nothing more is reported.
    pub fn is_ended(&self) -> bool {
        self.channel().ended
    }

    /// What turns audio of `sample_rate` Hz and `channels` channels (the
    /// device's) into the request's frames, reported here.
    pub fn writer(&self, sample_rate: u32, channels: u16) -> FrameWriter {
        FrameWriter {
            converter: Converter::new(sample_rate, usize::from(channels), &self.request),
            sink: self.clone(),
        }
    }
}

/// Turns the device's audio into the frames a capture asked for
/// ([`CaptureSink::writer`]): mixed to its channels, resampled to its
/// rate, cut into its frames, each reported with its level as soon as it
/// is whole. Kept by the thread the platform hands its buffers on.
pub struct FrameWriter {
    converter: Converter,
    sink: CaptureSink,
}

impl std::fmt::Debug for FrameWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FrameWriter")
            .field("sink", &self.sink)
            .finish_non_exhaustive()
    }
}

impl FrameWriter {
    /// Takes interleaved float samples in `-1.0..=1.0`. `false` once the
    /// capture ended.
    pub fn write_f32(&mut self, samples: &[f32]) -> bool {
        let sink = &self.sink;
        self.converter
            .push_f32(samples, &mut |pcm, level| _ = sink.frame(pcm, level));
        !sink.is_ended()
    }

    /// Takes interleaved 16-bit samples. `false` once the capture ended.
    pub fn write_i16(&mut self, samples: &[i16]) -> bool {
        let sink = &self.sink;
        self.converter
            .push_i16(samples, &mut |pcm, level| _ = sink.frame(pcm, level));
        !sink.is_ended()
    }

    /// Takes `frames` frames whose samples `sample(frame, channel)` gives
    /// (a platform's separate channel buffers).
    #[cfg_attr(not(any(target_os = "macos", target_os = "ios")), allow(dead_code))]
    pub(crate) fn write_with(
        &mut self,
        frames: usize,
        sample: impl Fn(usize, usize) -> f32,
    ) -> bool {
        let sink = &self.sink;
        self.converter
            .push_with(frames, sample, &mut |pcm, level| _ = sink.frame(pcm, level));
        !sink.is_ended()
    }

    /// Reports what was written of the last frame, as a shorter frame, as a
    /// stopped capture does before its end.
    pub fn flush(&mut self) {
        let sink = &self.sink;
        self.converter
            .flush(&mut |pcm, level| _ = sink.frame(pcm, level));
    }

    /// The capture's sink.
    pub fn sink(&self) -> &CaptureSink {
        &self.sink
    }
}

/// The receiving end of a capture's [`CaptureSink`].
struct CaptureEvents {
    channel: Arc<Mutex<Channel>>,
}

impl CaptureEvents {
    /// The next event; `None` after the end was taken.
    fn poll_next(&mut self, cx: &mut std::task::Context<'_>) -> Poll<Option<CaptureEvent>> {
        let mut channel = self.channel.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(event) = channel.events.pop_front() {
            return Poll::Ready(Some(event));
        }
        if channel.ended {
            return Poll::Ready(None);
        }
        channel.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

/// A capture's sink for `request` and the events it reports.
fn channel(request: CaptureRequest) -> (CaptureSink, CaptureEvents) {
    let max_frames = (MAX_QUEUED_MS / request.frame_ms.max(1)).max(1) as usize;
    let channel = Arc::new(Mutex::new(Channel {
        events: VecDeque::new(),
        waker: None,
        ended: false,
        max_frames,
        dropped: 0,
    }));
    (
        CaptureSink {
            channel: channel.clone(),
            request: Arc::new(request),
        },
        CaptureEvents { channel },
    )
}

/// A running capture of a [`MicrophoneBackend`] or of the platform: the
/// module calls it from the thread the app's code runs on, so it takes the
/// call to its capture's thread itself and never blocks.
pub trait CaptureControl: Send {
    /// Stops the microphone: what was recorded of the last frame as a
    /// shorter frame ([`FrameWriter::flush`]), then the end, through the
    /// capture's sink.
    fn stop(&mut self);
    /// Ends the capture at once, its microphone off. The module already
    /// ended the sink: what is reported after this is dropped.
    fn abort(&mut self);
}

/// Captures the microphone in place of the platform: an embedding app's
/// own capture, or a test's fake. Its functions must not call this
/// module's (they run while it holds the capture).
pub trait MicrophoneBackend: Send + Sync {
    /// Whether it captures now (TS: `Microphone.available()`).
    fn available(&self) -> bool {
        true
    }

    /// Starts a capture for the request of `events`
    /// ([`CaptureSink::request`]), reporting to it (from any thread) until
    /// it ends; what controls it.
    fn start(&self, events: CaptureSink) -> Box<dyn CaptureControl>;
}

/// The backend answering in place of the platform ([`set_backend`]).
static BACKEND: RwLock<Option<Arc<dyn MicrophoneBackend>>> = RwLock::new(None);

/// Captures with `backend` from now on (`None`: the platform again).
/// Process-wide on purpose, as the capture is: there is one microphone,
/// and the module's code is the process's, whichever surface asks. A
/// capture running keeps its backend.
pub fn set_backend(backend: Option<Arc<dyn MicrophoneBackend>>) {
    *BACKEND.write().unwrap_or_else(|e| e.into_inner()) = backend;
}

fn backend() -> Option<Arc<dyn MicrophoneBackend>> {
    BACKEND.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Whether the microphone can be captured here: on macOS, iOS, Android and
/// Windows devices with a microphone, in browsers with `getUserMedia` and
/// `AudioWorklet` in a secure context, or with a [`MicrophoneBackend`]
/// that captures; not on Linux nor in a terminal (the TUI host, on every
/// OS). Whether the user allows the microphone is asked when a capture
/// starts. In a task.
pub async fn available() -> bool {
    match backend() {
        Some(backend) => backend.available(),
        None if in_terminal() => none::available().await,
        None => platform::available().await,
    }
}

/// Whether the calling engine draws in a terminal (the TUI host, on any
/// OS): no platform capture runs there, whose prompts a terminal host does
/// not have.
fn in_terminal() -> bool {
    // `idiom` needs an engine's environment, which `try_os` tells is there.
    nsh_core::element::try_os().is_some()
        && nsh_core::element::idiom() == nsh_core::platform::Idiom::Terminal
}

/// The capture running in the process, until the next one replaces it or
/// its owner sees its end.
struct Running {
    id: u64,
    /// The engine that started it; `None`: Rust code on no engine's
    /// thread, an owner of its own.
    owner: Option<nsh_core::element::EngineId>,
    sink: CaptureSink,
    control: Box<dyn CaptureControl>,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

fn running() -> MutexGuard<'static, Option<Running>> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Ends the capture `running` at once, with `error`, and turns its
/// microphone off (unless it already ended).
fn abort(running: Running, error: Option<CaptureError>) {
    let Running {
        sink, mut control, ..
    } = running;
    if sink.end(error) {
        control.abort();
    }
}

/// How a capture `owner` starts ends the one `running`: without an error
/// when its own engine replaces it, with [`CaptureError::AudioCapture`]
/// when another engine takes the microphone.
fn displaced(
    running: &Running,
    owner: Option<nsh_core::element::EngineId>,
) -> Option<CaptureError> {
    (running.owner != owner).then_some(CaptureError::AudioCapture)
}

/// Starts capturing the microphone (TS: `Microphone.start`), as `request`
/// asks: the capture's events come from [`Capture::next`], in a task. One
/// capture runs at a time: starting another ends the one running (its
/// [`CaptureEvent::End`]: without an error when the same engine started
/// it, with [`CaptureError::AudioCapture`] when another did). It ends at
/// once with [`CaptureError::NotAllowed`] when the app whose engine thread
/// calls does not grant `microphone` ([`nsh_core::element::access`]; the
/// capture running is left alone then), with [`CaptureError::Failed`] for
/// a request [`CaptureRequest::check`] refuses, and with
/// [`CaptureError::Unavailable`] where nothing captures ([`available`]).
/// Code on no engine's thread is trusted: nothing is checked for it.
pub fn capture(request: CaptureRequest) -> Capture {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let checked = request.check();
    let (sink, events) = channel(request);
    let capture = Capture {
        id,
        events,
        ended: false,
    };
    // Refused before anything else: a refused request ends no capture.
    if let Err(why) = checked {
        log::error!("microphone: {why}");
        sink.end(Some(CaptureError::Failed));
        return capture;
    }
    if nsh_core::element::access().is_some_and(|access| !access.allows_microphone()) {
        log::warn!(
            target: "js",
            "the microphone is not granted: add `\"microphone\": true` to capabilities in nsh.json"
        );
        sink.end(Some(CaptureError::NotAllowed));
        return capture;
    }
    let owner = nsh_core::element::engine_id();
    // Held while the capture starts: one started meanwhile on another
    // engine's thread waits, then replaces this one.
    let mut running = running();
    if let Some(old) = running.take() {
        let error = displaced(&old, owner);
        abort(old, error);
    }
    let control = match backend() {
        Some(backend) => backend.start(sink.clone()),
        None if in_terminal() => none::start(sink.clone()),
        None => platform::start(sink.clone()),
    };
    *running = Some(Running {
        id,
        owner,
        sink,
        control,
    });
    capture
}

/// A running microphone capture ([`capture`]). Dropping it before its end
/// aborts it.
#[must_use = "a dropped capture is aborted"]
pub struct Capture {
    id: u64,
    events: CaptureEvents,
    ended: bool,
}

impl std::fmt::Debug for Capture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Capture")
            .field("id", &self.id)
            .field("ended", &self.ended)
            .finish_non_exhaustive()
    }
}

impl Capture {
    /// The capture's next event; `None` after its end.
    pub async fn next(&mut self) -> Option<CaptureEvent> {
        std::future::poll_fn(|cx| self.poll_next(cx)).await
    }

    /// Polls for the capture's next event ([`Self::next`]).
    pub fn poll_next(&mut self, cx: &mut std::task::Context<'_>) -> Poll<Option<CaptureEvent>> {
        let poll = self.events.poll_next(cx);
        if let Poll::Ready(None | Some(CaptureEvent::End { .. })) = poll
            && !self.ended
        {
            self.ended = true;
            // Its microphone is off: the capture no longer runs.
            let mut running = running();
            if running.as_ref().is_some_and(|r| r.id == self.id) {
                *running = None;
            }
        }
        poll
    }

    /// Stops the microphone: what was recorded of the last frame comes as
    /// a shorter frame, then the end.
    pub fn stop(&self) {
        if self.ended {
            return;
        }
        let mut running = running();
        if let Some(capture) = running.as_mut().filter(|r| r.id == self.id)
            && !capture.sink.is_ended()
        {
            capture.control.stop();
        }
    }

    /// Ends the capture at once, without an error; what was recorded of
    /// the last frame is dropped.
    pub fn abort(&self) {
        if self.ended {
            return;
        }
        let capture = {
            let mut running = running();
            if running.as_ref().is_some_and(|r| r.id == self.id) {
                running.take()
            } else {
                None
            }
        };
        if let Some(capture) = capture {
            abort(capture, None);
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.abort();
    }
}

/// Where NSH captures no audio: Linux, the terminal host on every OS
/// ([`in_terminal`]) and headless runs (whose captures the fake microphone
/// runs when the test installs it, [`FakeMicrophone`]).
mod none {
    use super::{CaptureControl, CaptureError, CaptureSink};

    pub(super) async fn available() -> bool {
        false
    }

    pub(super) fn start(events: CaptureSink) -> Box<dyn CaptureControl> {
        events.end(Some(CaptureError::Unavailable));
        Box::new(Ended)
    }

    /// A capture that ended as it started.
    struct Ended;

    impl CaptureControl for Ended {
        fn stop(&mut self) {}
        fn abort(&mut self) {}
    }
}

// --- JS ---------------------------------------------------------------------

/// Whether the calling VM may capture the microphone: why not when it may
/// not.
fn granted(sys: &System) -> Result<(), JsError> {
    if sys.access.allows_microphone() {
        return Ok(());
    }
    Err(JsError::access_denied(
        "the microphone is not granted: add `\"microphone\": true` to capabilities in nsh.json",
        "microphone",
        "",
    ))
}

/// The microphone's audio as PCM frames. Needs the `microphone`
/// capability when the app declares capabilities: without it `start`
/// throws `ERR_ACCESS_DENIED` (checked here, in the call).
#[module]
pub(crate) struct Microphone;

#[module]
impl Microphone {
    /// Resolves with whether the microphone can be captured here: on
    /// macOS, iOS, Android and Windows devices with a microphone, in
    /// browsers with `getUserMedia` and `AudioWorklet` (a secure context),
    /// or where the embedding app gave its own capture; `false` elsewhere
    /// (Linux, an app in a terminal), where a capture ends at once with
    /// `error: "unavailable"`. Whether the user allows the microphone is
    /// asked when a capture starts. It tells the platform only, so it
    /// needs no capability.
    pub(crate) async fn available() -> bool {
        crate::microphone::available().await
    }

    /// Starts capturing the microphone and returns the capture: its
    /// `start`, `frame` and `end` events report it. Frames come in the
    /// format asked for (16 kHz mono 16-bit PCM in 20 ms frames by
    /// default), whatever the device records. The system asks the user for
    /// the microphone the first time. One capture runs at a time, in the
    /// whole process: starting one ends the one running, with `end`
    /// without an error when this app started it, and with
    /// `error: "audio-capture"` when another app (another `AppView`) did.
    /// Throws `ERR_ACCESS_DENIED` (`permission` `"microphone"`) when the
    /// `microphone` capability is not granted, a `TypeError` for options of
    /// the wrong type, and a `RangeError` for a `sampleRate`, `channels`
    /// or `frameMs` out of range.
    pub(crate) fn start(
        options: Option<MicrophoneOptions>,
        sys: System,
        cx: CallCx<'_>,
    ) -> Result<MicrophoneCapture, JsError> {
        let request = options.unwrap_or_default().request()?;
        granted(&sys)?;
        let state = Rc::new(State::default());
        let cleanup = cx.on_cleanup({
            let state = Rc::downgrade(&state);
            move || {
                if let Some(state) = state.upgrade() {
                    state.abort();
                }
            }
        });
        cx.start(deliver(state.clone(), request, cleanup));
        Ok(MicrophoneCapture { state })
    }
}

/// How samples are encoded (`MicrophoneOptions.format`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub(crate) enum MicrophoneFormat {
    /// Signed 16-bit integers.
    #[prop(rename = "i16")]
    I16,
    /// 32-bit floats in -1 to 1.
    #[prop(rename = "f32")]
    F32,
}

/// How `Microphone.start` captures.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[prop(exact)]
pub(crate) struct MicrophoneOptions {
    /// Samples per second of each channel, 8000 to 48000 (16000 when not
    /// given).
    sample_rate: Option<u32>,
    /// 1 (mono, when not given) or 2 (stereo, interleaved).
    channels: Option<u32>,
    /// `"i16"` (when not given) or `"f32"`, little-endian.
    format: Option<MicrophoneFormat>,
    /// The length of a frame in milliseconds, 10 to 1000 (20 when not
    /// given).
    frame_ms: Option<u32>,
}

impl MicrophoneOptions {
    /// The request these options make, or why they make none.
    fn request(self) -> Result<CaptureRequest, JsError> {
        let mut request = CaptureRequest::default();
        if let Some(rate) = self.sample_rate {
            request.sample_rate = rate;
        }
        if let Some(channels) = self.channels {
            request.channels = u16::try_from(channels).unwrap_or(u16::MAX);
        }
        if let Some(format) = self.format {
            request.format = match format {
                MicrophoneFormat::I16 => SampleFormat::I16,
                MicrophoneFormat::F32 => SampleFormat::F32,
            };
        }
        if let Some(frame_ms) = self.frame_ms {
            request.frame_ms = frame_ms;
        }
        request.check().map_err(JsError::Range)?;
        Ok(request)
    }
}

/// A capture's events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub(crate) enum CaptureSessionEvent {
    Start,
    Frame,
    End,
}

/// The event the microphone turns on with (`on`'s first overload).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub(crate) enum CaptureStartEvent {
    Start,
}

/// The event each frame comes with (`on`'s second overload).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub(crate) enum CaptureFrameEvent {
    Frame,
}

/// The event a capture ends with (`on`'s third overload).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub(crate) enum CaptureEndEvent {
    End,
}

/// Why a capture failed (the `end` event's `error`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub(crate) enum CaptureErrorCode {
    /// The user, the system or the app's capabilities do not allow the
    /// microphone.
    #[prop(rename = "not-allowed")]
    NotAllowed,
    /// The microphone could not be used, or stopped being usable.
    #[prop(rename = "audio-capture")]
    AudioCapture,
    /// The platform captures no audio, or not now.
    #[prop(rename = "unavailable")]
    Unavailable,
    /// The capture failed for another reason.
    #[prop(rename = "failed")]
    Failed,
}

impl From<CaptureError> for CaptureErrorCode {
    fn from(error: CaptureError) -> Self {
        match error {
            CaptureError::NotAllowed => Self::NotAllowed,
            CaptureError::AudioCapture => Self::AudioCapture,
            CaptureError::Unavailable => Self::Unavailable,
            CaptureError::Failed => Self::Failed,
        }
    }
}

/// A frame of audio (the `frame` event).
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub(crate) struct MicrophoneFrame {
    /// The samples, interleaved, little-endian, in the format asked for.
    pcm: Vec<u8>,
    /// The root mean square of the samples, 0 (silence) to 1 (full scale).
    level: f64,
}

/// How a capture ended (the `end` event).
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub(crate) struct MicrophoneEnd {
    /// Why it failed; absent when it did not (stopped, aborted).
    #[prop(skip_none)]
    error: Option<CaptureErrorCode>,
}

/// What a listener gets.
#[derive(Debug, Clone)]
pub(crate) enum Payload {
    Start,
    Frame(MicrophoneFrame),
    End(MicrophoneEnd),
}

impl JsValue for Payload {
    fn ts_type(types: &mut TsTypes) -> String {
        format!(
            "{} | {}",
            <MicrophoneFrame as JsValue>::ts_type(types),
            <MicrophoneEnd as JsValue>::ts_type(types)
        )
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        Err(value.expected("no value (a payload goes to JS only)"))
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        match self {
            Payload::Start => Ret::into_js((), host),
            Payload::Frame(frame) => frame.to_js(host),
            Payload::End(end) => end.to_js(host),
        }
    }
}

/// Listeners per event of one capture, at most.
const MAX_LISTENERS: usize = 64;

/// A capture's listeners with their ids, by [`CaptureSessionEvent`].
type Listeners = [Vec<(u32, Callback<Payload>)>; 3];

/// One capture as its object and its task see it.
#[derive(Default)]
struct State {
    /// `start`, `frame` and `end` listeners with their ids, released at
    /// the end.
    listeners: RefCell<Listeners>,
    next_listener: Cell<u32>,
    /// The capture, once the task started it; `None` again at the end.
    capture: RefCell<Option<Capture>>,
    /// `stop()` came before the task started the capture.
    stop_asked: Cell<bool>,
    /// How it ended, once it has.
    ended: RefCell<Option<MicrophoneEnd>>,
}

impl State {
    fn post(&self, event: CaptureSessionEvent, payload: Payload) {
        for (_, listener) in &self.listeners.borrow()[event as usize] {
            listener.post(payload.clone());
        }
    }

    /// Ends the capture: the `end` listeners get `end`, then every
    /// listener goes.
    fn finish(&self, error: Option<CaptureError>) {
        if self.ended.borrow().is_some() {
            return;
        }
        let end = MicrophoneEnd {
            error: error.map(CaptureErrorCode::from),
        };
        *self.ended.borrow_mut() = Some(end.clone());
        // Taken out first: dropping it aborts nothing once it ended.
        let capture = self.capture.borrow_mut().take();
        drop(capture);
        let listeners = std::mem::take(&mut *self.listeners.borrow_mut());
        for (_, listener) in &listeners[CaptureSessionEvent::End as usize] {
            listener.post(Payload::End(end.clone()));
        }
    }

    fn stop(&self) {
        if self.ended.borrow().is_some() {
            return;
        }
        match &*self.capture.borrow() {
            Some(capture) => capture.stop(),
            None => self.stop_asked.set(true),
        }
    }

    fn abort(&self) {
        if self.ended.borrow().is_some() {
            return;
        }
        if let Some(capture) = &*self.capture.borrow() {
            capture.abort();
        }
        // At once, without waiting for the microphone: nothing comes after.
        self.finish(None);
    }
}

/// Starts the capture and posts its events to the listeners until it ends.
/// In a task: the engine's capabilities are read there
/// ([`nsh_core::element::access`]).
async fn deliver(state: Rc<State>, request: CaptureRequest, cleanup: Cleanup) {
    if state.ended.borrow().is_none() {
        let capture = capture(request);
        if state.stop_asked.get() {
            capture.stop();
        }
        *state.capture.borrow_mut() = Some(capture);
        loop {
            let event = std::future::poll_fn(|cx| match &mut *state.capture.borrow_mut() {
                Some(capture) => capture.poll_next(cx),
                None => Poll::Ready(None),
            })
            .await;
            match event {
                Some(CaptureEvent::Start) => state.post(CaptureSessionEvent::Start, Payload::Start),
                Some(CaptureEvent::Frame { pcm, level }) => state.post(
                    CaptureSessionEvent::Frame,
                    Payload::Frame(MicrophoneFrame {
                        pcm,
                        level: f64::from(level),
                    }),
                ),
                Some(CaptureEvent::End { error }) => {
                    state.finish(error);
                    break;
                }
                // Aborted here (`abort()`, the owner went).
                None => break,
            }
        }
    }
    // An owner that lives long must not collect one cleanup per capture.
    cleanup.release();
}

/// A microphone capture `Microphone.start` started.
#[class]
pub(crate) struct MicrophoneCapture {
    state: Rc<State>,
}

#[class]
impl MicrophoneCapture {
    /// Calls `listener` in JS's next turn: `start` once the microphone is
    /// on; `frame` for each frame, with its PCM bytes (`pcm`, a
    /// `Uint8Array` in the format asked for) and its level (`level`, the
    /// root mean square of its samples, 0 to 1); `end` once, last, with
    /// the `error` when it failed (`not-allowed`, `audio-capture`,
    /// `unavailable`, `failed`). An `end` listener added after the end
    /// gets it too. Returns a function that stops it; it also stops when
    /// what called `on` goes (a component), and every listener goes with
    /// the end.
    #[overload(fn(event: CaptureStartEvent, listener: Callback<()>) -> Stop)]
    #[overload(fn(event: CaptureFrameEvent, #[args(frame)] listener: Callback<MicrophoneFrame>) -> Stop)]
    #[overload(fn(event: CaptureEndEvent, #[args(end)] listener: Callback<MicrophoneEnd>) -> Stop)]
    pub(crate) fn on(
        &self,
        event: CaptureSessionEvent,
        #[args(payload)] listener: Callback<Payload>,
    ) -> Result<Stop, JsError> {
        let ended = self.state.ended.borrow().clone();
        if let Some(end) = ended {
            if event == CaptureSessionEvent::End {
                listener.post(Payload::End(end));
            }
            return Ok(Stop::new(|| {}));
        }
        let id = self.state.next_listener.get();
        self.state.next_listener.set(id.wrapping_add(1));
        let mut listeners = self.state.listeners.borrow_mut();
        let list = &mut listeners[event as usize];
        if list.len() >= MAX_LISTENERS {
            return Err(JsError::Error(format!(
                "a microphone capture takes at most {MAX_LISTENERS} listeners per event"
            ))
            .with_code(codes::QUOTA_EXCEEDED));
        }
        list.push((id, listener));
        let state: Weak<State> = Rc::downgrade(&self.state);
        Ok(Stop::new(move || {
            if let Some(state) = state.upgrade() {
                state.listeners.borrow_mut()[event as usize].retain(|(i, _)| *i != id);
            }
        }))
    }

    /// Whether the capture ended (its `end` came or is coming).
    #[getter]
    pub(crate) fn ended(&self) -> bool {
        self.state.ended.borrow().is_some()
    }

    /// Stops the microphone: what was recorded of the last frame comes as
    /// a shorter `frame`, then `end`. Does nothing once the capture has
    /// ended.
    pub(crate) fn stop(&self) {
        self.state.stop();
    }

    /// Ends the capture at once, without an error: `end` comes next, and
    /// what was recorded of the last frame is dropped. Nothing once it
    /// ended.
    pub(crate) fn abort(&self) {
        self.state.abort();
    }
}

#[cfg(test)]
mod tests;
