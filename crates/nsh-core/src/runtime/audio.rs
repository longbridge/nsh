//! `nsh`'s `Sound` and `AudioPlayer` ([`crate::audio`],
//! `docs/dev/audio-design.md`): short sounds decoded into memory and played
//! any number of times, and long audio streamed by a player. Needs the
//! `audio` capability when the app declares capabilities: without it
//! `Sound.load` rejects and `new AudioPlayer` throws `ERR_ACCESS_DENIED`
//! (checked here, in the call; the core also refuses Rust components'
//! sounds and players, which fail with `not-allowed`).

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    task::{Poll, Waker},
    time::Duration,
};

use crate::{
    audio::{AudioError, AudioEvent, PlayerSettings, check_rate, check_volume},
    element::{
        AudioFailure, CallCx, Callback, Cleanup, JsError, JsHost, JsIn, JsObject, JsOwned, JsValue,
        Later, PropEnum, PropError, Ret, SoundSource, Stop, System, TsTypes, class, codes,
    },
    image::ImageData,
};

/// What a pending `play()` rejects with when interrupted by `pause()`,
/// matching WHATWG's `AbortError` and Node's `ABORT_ERR`.
fn play_aborted() -> JsError {
    JsError::Error("the play() request was interrupted by a pause".into())
        .with("name", "AbortError")
        .with_code("ABORT_ERR")
}

/// The error a failure rejects or reports with: its `code` the
/// runtime's (`ERR_ACCESS_DENIED`, `ERR_NSH_QUOTA_EXCEEDED`,
/// `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`) where it has one, else an
/// `Error` with the audio error's name as `code`.
fn thrown(failure: AudioFailure, src: &str) -> JsError {
    match failure.error {
        AudioError::NotAllowed => {
            let permission = permission_of(&failure);
            JsError::access_denied(failure.message, permission, src)
        }
        AudioError::QuotaExceeded => {
            JsError::Error(failure.message).with_code(codes::QUOTA_EXCEEDED)
        }
        AudioError::Unavailable => JsError::Error(failure.message).with_code(codes::UNAVAILABLE),
        error => JsError::Error(failure.message).with_code(error.as_str()),
    }
}

/// The capability a refusal names: the one the core recorded, or, for a
/// player's, the one its message ends with (the core words it without the
/// app's text, [`crate::core::SOURCE_NOT_GRANTED`]); else as before.
fn permission_of(failure: &AudioFailure) -> &'static str {
    if let Some(permission) = failure.permission {
        return permission;
    }
    match failure
        .message
        .strip_prefix(crate::core::SOURCE_NOT_GRANTED)
    {
        Some("fs") => "fs",
        Some(_) => "network",
        None if failure.message.contains("network") => "network",
        None => "audio",
    }
}

/// Whether the app may make sound and load `src`: why not when it may not.
fn granted(sys: &System, src: &str) -> Result<(), JsError> {
    if !sys.access.allows_audio() {
        return Err(JsError::access_denied(
            "sound is not granted: add `\"audio\": true` to capabilities in nsh.json",
            "audio",
            src,
        ));
    }
    let remote = src.starts_with("http://") || src.starts_with("https://");
    if remote && !sys.access.allows_media(src) {
        return Err(JsError::access_denied(
            format!("`{src}` is not granted by capabilities.network in nsh.json"),
            "network",
            src,
        ));
    }
    Ok(())
}

/// A volume from JS, checked.
fn volume(value: Option<f64>) -> Result<f32, JsError> {
    value.map_or(Ok(1.0), |v| check_volume(v as f32).map_err(JsError::Range))
}

/// A rate from JS, checked.
fn rate(value: Option<f64>) -> Result<f32, JsError> {
    value.map_or(Ok(1.0), |v| check_rate(v as f32).map_err(JsError::Range))
}

/// A sound's source from JS: a URL or path, or a sound file's bytes.
impl JsValue for SoundSource {
    fn ts_type(_types: &mut TsTypes) -> String {
        "string | Uint8Array".into()
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        if let Some(src) = value.as_string() {
            // Its bytes now: revoked later, it still loads. The browser
            // fetches its own.
            #[cfg(not(target_arch = "wasm32"))]
            if src.starts_with("blob:")
                && let Some((_, data)) = value.host().image_blob(&src)
            {
                return Ok(Self::Bytes(data));
            }
            return Ok(Self::Url(src));
        }
        value
            .as_bytes()
            .map(Self::from)
            .ok_or_else(|| value.expected("a string or a Uint8Array"))
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        match self {
            Self::Url(src) => src.to_js(host),
            Self::Bytes(bytes) => bytes.to_vec().to_js(host),
        }
    }
}

/// An `AudioPlayer`'s `src` from JS: a string, with the bytes of a `blob:`
/// URL, taken now so that revoking it later changes nothing.
pub(crate) struct PlayerSource {
    src: String,
    /// The blob's media type and bytes.
    blob: Option<(String, ImageData)>,
}

impl JsValue for PlayerSource {
    fn ts_type(types: &mut TsTypes) -> String {
        <String as JsValue>::ts_type(types)
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        let src = <String as JsValue>::from_js(value)?;
        // The browser fetches its own URLs.
        let blob = if cfg!(not(target_arch = "wasm32")) && src.starts_with("blob:") {
            value.host().image_blob(&src).map(|(key, data)| {
                let mime = key
                    .strip_prefix("data:")
                    .and_then(|rest| rest.split_once(';'))
                    .map_or("", |(mime, _)| mime);
                (mime.to_owned(), data)
            })
        } else {
            None
        };
        Ok(Self { src, blob })
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        self.src.to_js(host)
    }
}

/// A short sound decoded into memory, played any number of times,
/// overlapping: feedback, alerts, notices. Load it ahead with
/// `Sound.load`, then `play()` starts at once. Sounds are at most 5 s
/// long and 8 MB encoded; longer audio is an `AudioPlayer`'s. `dispose()`
/// stops its plays and frees it, unless another `Sound` holds the same
/// source; when nothing refers to it any more or what loaded it goes (a
/// component), its plays end first.
#[class]
pub(crate) struct Sound {
    sound: Rc<RefCell<Slot>>,
}

/// What a [`Sound`] holds.
#[derive(Default)]
enum Slot {
    /// Nothing: it loads, or was disposed.
    #[default]
    Empty,
    Loaded(crate::element::Sound),
    /// What loaded it went: it plays no more, and what still played can be
    /// stopped.
    Released(crate::element::ReleasedSound),
}

impl Slot {
    fn sound(&self) -> Option<&crate::element::Sound> {
        match self {
            Slot::Loaded(sound) => Some(sound),
            _ => None,
        }
    }
}

#[class]
impl Sound {
    /// Resolves with whether sound plays here: `false` where nothing plays
    /// it, and `load` then rejects with
    /// `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`.
    pub(crate) fn available() -> Later<bool> {
        Later::new(async { Ok::<_, JsError>(crate::element::audio_available().await) })
    }

    /// Loads a sound and decodes it into memory: from `src`, a bundled
    /// asset's path, `file:`, `data:`, `blob:`, or an `http(s)` URL `network`
    /// grants, or the encoded bytes of a sound file (a `Uint8Array`: one the
    /// app made or downloaded), whose format is read from them. Loading a
    /// source (or bytes) loaded already shares it. Rejects with
    /// `ERR_ACCESS_DENIED` when the `audio` capability (or `network`, for a
    /// remote source) is not granted, `ERR_NSH_QUOTA_EXCEEDED` past a
    /// limit (8 MB encoded, 5 s long, 64 sounds, 16 MB decoded in all),
    /// `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM` where nothing plays sound, and
    /// an `Error` with `code` `"network"`, `"decode"` or `"not-supported"`
    /// when it cannot be read or decoded.
    pub(crate) fn load(src: SoundSource, sys: System, cx: CallCx<'_>) -> Later<Sound> {
        // What a denial names: the source, or nothing for bytes.
        let resource = match &src {
            SoundSource::Url(src) => src.clone(),
            _ => String::new(),
        };
        let checked = granted(&sys, &resource);
        let slot: Rc<RefCell<Slot>> = Rc::default();
        // What loaded it goes: the sound goes with it.
        let cleanup = cx.on_cleanup({
            let slot = Rc::downgrade(&slot);
            move || {
                if let Some(slot) = slot.upgrade() {
                    let held = slot.take();
                    if let Slot::Loaded(sound) = held {
                        slot.replace(Slot::Released(sound.release()));
                    }
                }
            }
        });
        Later::new(async move {
            checked?;
            match crate::element::load_sound(src).await {
                Ok(sound) => {
                    *slot.borrow_mut() = Slot::Loaded(sound);
                    // Kept: the owner frees it.
                    drop(cleanup);
                    Ok(Sound { sound: slot })
                }
                Err(failure) => {
                    cleanup.release();
                    Err(thrown(failure, &resource))
                }
            }
        })
    }

    /// Plays the sound over what plays, at `volume` (0 to 1, 1 when not
    /// given) and `rate` (0.5 to 2, 1 when not given; the pitch goes with
    /// it). Throws a `RangeError` for a value out of range; a muted device
    /// is silence, not an error. Nothing once it was freed.
    pub(crate) fn play(&self, options: Option<PlayOptions>) -> Result<(), JsError> {
        let options = options.unwrap_or_default();
        let volume = volume(options.volume)?;
        let rate = rate(options.rate)?;
        if let Some(sound) = self.sound.borrow().sound() {
            sound.play(volume, rate);
        }
        Ok(())
    }

    /// Stops every play of the sound.
    pub(crate) fn stop(&self) {
        match &*self.sound.borrow() {
            Slot::Empty => {}
            Slot::Loaded(sound) => sound.stop(),
            Slot::Released(released) => released.stop(),
        }
    }

    /// How long it plays, in seconds (0 once freed).
    #[getter]
    pub(crate) fn duration(&self) -> f64 {
        self.sound
            .borrow()
            .sound()
            .map_or(0.0, |s| s.duration().as_secs_f64())
    }
}

impl Sound {
    /// Its object was disposed ([`disposed`]), rather than collected.
    fn dispose(&self) {
        match self.sound.take() {
            Slot::Empty => {}
            Slot::Loaded(sound) => sound.dispose(),
            Slot::Released(released) => released.stop(),
        }
    }
}

/// A class's value whose JS object's `dispose()` was called, before it
/// drops: a sound's plays end there, and go on when its object is merely
/// collected.
///
/// Generic, so that only the class of `Sound` links it (`audio-gate`).
pub(crate) fn disposed<C: 'static>(value: &C) {
    if let Some(sound) = (value as &dyn std::any::Any).downcast_ref::<Sound>() {
        sound.dispose();
    }
}

/// How `Sound.play` plays.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[prop(exact)]
pub(crate) struct PlayOptions {
    /// From 0 (silent) to 1 (as recorded, when not given).
    volume: Option<f64>,
    /// From 0.5 to 2 (1 when not given); the pitch goes with it.
    rate: Option<f64>,
}

/// How an `AudioPlayer` plays.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[prop(exact)]
pub(crate) struct AudioPlayerOptions {
    /// From 0 (silent) to 1 (as recorded, when not given).
    volume: Option<f64>,
    /// From 0.5 to 2 (1 when not given); the pitch is kept where the
    /// platform can.
    rate: Option<f64>,
    /// Starts again at its end, without `end` (false when not given).
    r#loop: Option<bool>,
}

/// Where a player is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub(crate) enum AudioPlayerState {
    /// Nothing asked yet, or failed (`error` said why).
    Idle,
    /// Loading its source, or waiting for data.
    Loading,
    /// Playing.
    Playing,
    /// Paused.
    Paused,
    /// Played to its end.
    Ended,
}

/// A player's events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub(crate) enum AudioPlayerEvent {
    Load,
    Progress,
    Buffer,
    End,
    Error,
}

/// The event a player knows its duration with (`on`'s first overload).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub(crate) enum AudioLoadEvent {
    Load,
}

/// The event a player reports where it is with (`on`'s second overload).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub(crate) enum AudioProgressEvent {
    Progress,
}

/// The event a player waits for data with (`on`'s third overload).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub(crate) enum AudioBufferEvent {
    Buffer,
}

/// The event a player ends with (`on`'s fourth overload).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub(crate) enum AudioEndEvent {
    End,
}

/// The event a player fails with (`on`'s fifth overload).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub(crate) enum AudioErrorEvent {
    Error,
}

/// A player knows its duration (the `load` event).
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub(crate) struct AudioLoad {
    /// In seconds; `Infinity` for a live stream.
    duration: f64,
}

/// Where a player is (the `progress` event).
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub(crate) struct AudioProgress {
    /// Its position, in seconds.
    current_time: f64,
    /// Its duration, in seconds (`NaN` while unknown, `Infinity` live).
    duration: f64,
}

/// A player waits for data, or stopped waiting (the `buffer` event).
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub(crate) struct AudioBuffering {
    /// It waits.
    buffering: bool,
}

/// Why a player failed (the `error` event).
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub(crate) struct AudioErrorInfo {
    /// `"not-allowed"`, `"network"`, `"decode"`, `"not-supported"`,
    /// `"quota-exceeded"`, `"unavailable"` or `"failed"`.
    code: String,
    /// What happened, in words.
    message: String,
}

/// What a listener gets.
#[derive(Debug, Clone)]
pub(crate) enum Payload {
    Load(AudioLoad),
    Progress(AudioProgress),
    Buffer(AudioBuffering),
    End,
    Error(AudioErrorInfo),
}

impl JsValue for Payload {
    fn ts_type(types: &mut TsTypes) -> String {
        format!(
            "{} | {} | {} | {}",
            <AudioLoad as JsValue>::ts_type(types),
            <AudioProgress as JsValue>::ts_type(types),
            <AudioBuffering as JsValue>::ts_type(types),
            <AudioErrorInfo as JsValue>::ts_type(types)
        )
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        Err(value.expected("no value (a payload goes to JS only)"))
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        match self {
            Payload::Load(load) => load.to_js(host),
            Payload::Progress(progress) => progress.to_js(host),
            Payload::Buffer(buffer) => buffer.to_js(host),
            Payload::End => Ret::into_js((), host),
            Payload::Error(error) => error.to_js(host),
        }
    }
}

/// Listeners per event of one player, at most.
const MAX_LISTENERS: usize = 64;

/// A player's listeners with their ids, by [`AudioPlayerEvent`].
type Listeners = [Vec<(u32, Callback<Payload>)>; 5];

/// What a JS call asks of the player's task before the current turn flushes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Queued {
    Play,
    Preload,
    Pause,
    Seek(Duration),
}

/// A `play()` waiting for the player to play.
type PlayWait = Rc<RefCell<(Option<Result<(), JsError>>, Option<Waker>)>>;

/// One player as its object and its task see it.
#[derive(Default)]
struct State {
    src: String,
    /// Kept for the task that opens the player.
    blob: RefCell<Option<(String, ImageData)>>,
    listeners: RefCell<Listeners>,
    next_listener: Cell<u32>,
    /// The core's player, once the task opened it; `None` again when it
    /// closed.
    player: RefCell<Option<crate::element::AudioPlayer>>,
    /// Commands queued during the current JS turn (or before open), coalesced
    /// before `run` flushes them to the backend.
    queued: RefCell<Vec<Queued>>,
    settings: Cell<PlayerSettings>,
    /// The volume and rate as the app gave them (the settings hold `f32`s,
    /// which would read back as `0.800000011920929`).
    given: Cell<(f64, f64)>,
    state: Cell<Option<AudioPlayerState>>,
    position: Cell<Duration>,
    /// `None` while unknown, `Some(None)` a live stream.
    duration: Cell<Option<Option<Duration>>>,
    plays: RefCell<Vec<PlayWait>>,
    /// `run`'s task waker, reused by [`Self::sync`] so draining queued events
    /// before a JS call never clobbers the channel's wake registration, and
    /// woken when JS queues a turn command.
    task_waker: RefCell<Option<Waker>>,
    /// App-initiated `Pause` command flushed to the backend whose `Paused`
    /// acknowledgement has not arrived yet. Strictly bounded to `0 | 1` by the
    /// single-pause flush barrier in [`Self::flush_queued_with`].
    pending_pauses: Cell<u32>,
    /// Mirrors the backend's 1-bit `unpaused` state: set when `Play` is
    /// dispatched or an unsolicited `Playing` arrives while
    /// `pending_pauses == 0`, and cleared on an unsolicited `Paused`, a
    /// dispatched `Pause`, stream EOF, or `close()`. Determines whether a
    /// native/Android `Pause` owes a `Paused` acknowledgement.
    backend_unpaused: Cell<bool>,
    /// `true` after an in-flight `Play` (`sent_play_active`) saw `Failed` while
    /// `pending_pauses == 0`, until the next dispatched `Play`, settled
    /// `Paused`, accepted `Playing`, `Ended`, flushed no-ack `Pause`, stream
    /// EOF, or `close()`. Isolates an unpopped zombie `Play` from an
    /// OS-initiated resume while `state == Paused`.
    zombie_play_possible: Cell<bool>,
    /// `true` after an unsolicited OS `Paused` transitioned to `Paused`, so a
    /// subsequent app `pause()` still dispatches `Pause` once (allowing native
    /// backends to clear `held` / abandon audio focus).
    os_paused: Cell<bool>,
    /// `true` once the backend event stream returned `Poll::Ready(None)`
    /// (`sink.close()`) without `self.closed`.
    stream_ended: Cell<bool>,
    /// Most recent `AudioEvent::Failed`, cleared on recovery or `close()`.
    last_error: RefCell<Option<(AudioError, String)>>,
    /// `true` once the current `last_error` has settled `plays` and posted
    /// `AudioPlayerEvent::Error`.
    error_surfaced: Cell<bool>,
    /// Backend reported `Playing` and no subsequent `Pause`, `Ended`, or
    /// `Failed` has cleared it.
    backend_playing: Cell<bool>,
    /// Backend reported `Buffer { buffering: true }` without a subsequent
    /// `Buffer { buffering: false }`, `Playing`, `Paused`, `Ended`, or `Failed`.
    backend_buffering: Cell<bool>,
    /// `flush_queued` has dispatched `Play` to the backend and no subsequent
    /// `Pause`, `Ended`, or `Failed` has cleared it.
    sent_play_active: Cell<bool>,
    /// `true` once `flush_queued_with` has dispatched `Preload` or `Play` to
    /// the backend; distinguishes an `Open`-time failure (which must reject a
    /// pre-open `play()` immediately instead of dispatching a dead `Resume`)
    /// from a stale failure racing a queued retry `Play`.
    dispatched_load: Cell<bool>,
    closed: Cell<bool>,
    #[cfg(test)]
    posted_errors: RefCell<Vec<String>>,
}

impl State {
    fn post(&self, event: AudioPlayerEvent, payload: Payload) {
        #[cfg(test)]
        if matches!(event, AudioPlayerEvent::Error)
            && let Payload::Error(ref info) = payload
        {
            self.posted_errors.borrow_mut().push(info.code.clone());
        }
        for (_, listener) in &self.listeners.borrow()[event as usize] {
            listener.post(payload.clone());
        }
    }

    fn state(&self) -> AudioPlayerState {
        self.state.get().unwrap_or(AudioPlayerState::Idle)
    }

    fn wake_task(&self) {
        let waker = self.task_waker.borrow().clone();
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    fn release_pending_pause(&self, pending: u32) {
        self.pending_pauses.set(pending - 1);
        if pending == 1 && !self.queued.borrow().is_empty() {
            self.wake_task();
        }
    }

    fn queue_preload(&self) -> bool {
        if self.closed.get() || self.stream_ended.get() {
            return false;
        }
        let mut q = self.queued.borrow_mut();
        if !q.contains(&Queued::Preload) && !q.contains(&Queued::Play) {
            q.push(Queued::Preload);
            return true;
        }
        false
    }

    fn has_unsent_play(&self) -> bool {
        self.queued.borrow().contains(&Queued::Play)
    }

    fn has_queued_pause(&self) -> bool {
        self.queued.borrow().contains(&Queued::Pause)
    }

    fn terminal_play_error(&self) -> JsError {
        if !self.closed.get()
            && let Some((error, message)) = self.last_error.borrow().clone()
        {
            return thrown(
                AudioFailure {
                    error,
                    message,
                    permission: None,
                },
                &self.src,
            );
        }
        JsError::Error("the player was closed".into())
    }

    fn surface_last_error(&self) -> bool {
        if self.error_surfaced.get() {
            return false;
        }
        let Some((error, message)) = self.last_error.borrow().clone() else {
            return false;
        };
        if !self.dispatched_load.get() {
            self.queued
                .borrow_mut()
                .retain(|q| !matches!(q, Queued::Play | Queued::Preload));
        }
        self.os_paused.set(false);
        self.error_surfaced.set(true);
        self.state.set(Some(AudioPlayerState::Idle));
        self.settle(Err(thrown(
            AudioFailure {
                error,
                message: message.clone(),
                permission: None,
            },
            &self.src,
        )));
        self.post(
            AudioPlayerEvent::Error,
            Payload::Error(AudioErrorInfo {
                code: error.as_str().into(),
                message,
            }),
        );
        true
    }

    fn finish_stream_eof(&self) {
        if self.closed.get() || self.stream_ended.get() {
            return;
        }
        let waker = self.task_waker.take();
        self.stream_ended.set(true);
        self.queued.borrow_mut().clear();
        self.pending_pauses.set(0);
        self.backend_unpaused.set(false);
        self.zombie_play_possible.set(false);
        self.os_paused.set(false);
        self.backend_playing.set(false);
        self.backend_buffering.set(false);
        self.sent_play_active.set(false);
        self.dispatched_load.set(false);
        if !self.surface_last_error() && !self.plays.borrow().is_empty() {
            self.state.set(Some(AudioPlayerState::Idle));
            let err = self.terminal_play_error();
            self.settle(Err(err));
        }
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    fn sync_with(&self, mut poll_event: impl FnMut() -> Poll<Option<AudioEvent>>) {
        while !self.closed.get() && !self.stream_ended.get() {
            match poll_event() {
                Poll::Ready(Some(event)) => self.apply_event(event),
                Poll::Ready(None) => {
                    self.finish_stream_eof();
                    break;
                }
                Poll::Pending => break,
            }
        }
    }

    fn sync(&self) {
        if self.closed.get() || self.stream_ended.get() {
            return;
        }
        let Some(waker) = self.task_waker.borrow().clone() else {
            return;
        };
        let mut cx = std::task::Context::from_waker(&waker);
        self.sync_with(|| {
            let mut player = self.player.borrow_mut();
            match &mut *player {
                Some(player) => player.poll_next(&mut cx),
                None => Poll::Pending,
            }
        });
    }

    fn begin_play_with(&self, wait: PlayWait, sync: impl FnOnce()) -> bool {
        if self.closed.get() {
            wait.borrow_mut().0 = Some(Err(JsError::Error("the player was closed".into())));
            return false;
        }
        if self.stream_ended.get() {
            wait.borrow_mut().0 = Some(Err(self.terminal_play_error()));
            return false;
        }
        self.queued
            .borrow_mut()
            .retain(|q| !matches!(q, Queued::Pause | Queued::Preload));
        sync();
        if self.closed.get() {
            wait.borrow_mut().0 = Some(Err(JsError::Error("the player was closed".into())));
            return false;
        }
        if self.stream_ended.get() {
            wait.borrow_mut().0 = Some(Err(self.terminal_play_error()));
            return false;
        }
        self.queued
            .borrow_mut()
            .retain(|q| !matches!(q, Queued::Pause | Queued::Preload));
        self.os_paused.set(false);
        if self.pending_pauses.get() == 0 && self.queued.borrow().is_empty() {
            if self.backend_playing.get() {
                if !self.backend_buffering.get() {
                    self.zombie_play_possible.set(false);
                    self.state.set(Some(AudioPlayerState::Playing));
                    wait.borrow_mut().0 = Some(Ok(()));
                } else {
                    self.state.set(Some(AudioPlayerState::Loading));
                    self.plays.borrow_mut().push(wait);
                }
                return false;
            }
            if self.sent_play_active.get() {
                self.state.set(Some(AudioPlayerState::Loading));
                self.plays.borrow_mut().push(wait);
                return false;
            }
        }
        self.state.set(Some(AudioPlayerState::Loading));
        self.plays.borrow_mut().push(wait);
        {
            let mut q = self.queued.borrow_mut();
            if !q.contains(&Queued::Play) {
                q.push(Queued::Play);
            }
        }
        true
    }

    fn pause_turn_with(&self, sync: impl FnOnce()) -> bool {
        sync();
        if self.closed.get() || self.stream_ended.get() {
            return false;
        }
        if !matches!(
            self.state(),
            AudioPlayerState::Loading | AudioPlayerState::Playing
        ) && self.plays.borrow().is_empty()
            && !self.os_paused.get()
        {
            return false;
        }
        let was_os_paused = self.os_paused.replace(false);
        self.state.set(Some(AudioPlayerState::Paused));
        self.settle(Err(play_aborted()));
        let mut had_play = false;
        {
            let mut q = self.queued.borrow_mut();
            let mut seen_preload = false;
            let mut out = Vec::with_capacity(q.len());
            for item in q.drain(..) {
                match item {
                    Queued::Play => {
                        had_play = true;
                        if !seen_preload {
                            seen_preload = true;
                            out.push(Queued::Preload);
                        }
                    }
                    Queued::Preload => {
                        if !seen_preload {
                            seen_preload = true;
                            out.push(Queued::Preload);
                        }
                    }
                    other => out.push(other),
                }
            }
            out.dedup();
            *q = out;
            if !self.sent_play_active.get() && !was_os_paused {
                return had_play;
            }
            if !q.contains(&Queued::Pause) {
                q.push(Queued::Pause);
            }
        }
        true
    }

    fn flush_queued_with(
        &self,
        always_acks_pause: bool,
        poll_event: impl FnMut() -> Poll<Option<AudioEvent>>,
        mut dispatch: impl FnMut(Queued),
    ) {
        if self.closed.get() || self.stream_ended.get() {
            self.queued.borrow_mut().clear();
            return;
        }
        self.sync_with(poll_event);
        if self.closed.get() || self.stream_ended.get() {
            self.queued.borrow_mut().clear();
            return;
        }
        if self.pending_pauses.get() > 0 {
            return;
        }
        let cmds = self.queued.take();
        let mut it = cmds.into_iter();
        while let Some(cmd) = it.next() {
            if self.closed.get() || self.stream_ended.get() {
                self.queued.borrow_mut().clear();
                return;
            }
            if self.pending_pauses.get() > 0
                && matches!(cmd, Queued::Play | Queued::Preload | Queued::Pause)
            {
                let mut q = self.queued.borrow_mut();
                let mut rest = Vec::with_capacity(1 + it.len() + q.len());
                rest.push(cmd);
                rest.extend(it);
                rest.append(&mut *q);
                *q = rest;
                return;
            }
            match cmd {
                Queued::Preload => {
                    if !self.sent_play_active.get() {
                        self.dispatched_load.set(true);
                        dispatch(Queued::Preload);
                    }
                }
                Queued::Seek(position) => dispatch(Queued::Seek(position)),
                Queued::Play => {
                    if self.backend_playing.get() {
                        if !self.backend_buffering.get() {
                            self.zombie_play_possible.set(false);
                            self.os_paused.set(false);
                            self.state.set(Some(AudioPlayerState::Playing));
                            self.settle(Ok(()));
                        }
                        continue;
                    }
                    if self.sent_play_active.get() {
                        continue;
                    }
                    self.dispatched_load.set(true);
                    self.zombie_play_possible.set(false);
                    *self.last_error.borrow_mut() = None;
                    self.error_surfaced.set(false);
                    self.sent_play_active.set(true);
                    self.backend_unpaused.set(true);
                    dispatch(Queued::Play);
                }
                Queued::Pause => {
                    let was_unpaused = self.backend_unpaused.replace(false);
                    let expect_ack = always_acks_pause || was_unpaused;
                    self.backend_playing.set(false);
                    self.backend_buffering.set(false);
                    self.sent_play_active.set(false);
                    if expect_ack {
                        self.pending_pauses
                            .set(self.pending_pauses.get().saturating_add(1));
                    } else {
                        self.zombie_play_possible.set(false);
                    }
                    dispatch(Queued::Pause);
                    if !expect_ack
                        && !self.closed.get()
                        && !self.stream_ended.get()
                        && !((self.has_unsent_play() && self.dispatched_load.get())
                            || self.has_queued_pause())
                    {
                        self.surface_last_error();
                    }
                }
            }
        }
    }

    fn flush_queued(&self, cx: &mut std::task::Context<'_>) {
        // On Web (`nsh.js`), `playerPause` always emits `Paused` even when the
        // element was already paused by the OS; native/Android/headless
        // backends emit `Paused` iff their 1-bit `unpaused` flag is set.
        self.flush_queued_with(
            cfg!(target_arch = "wasm32"),
            || {
                let mut player = self.player.borrow_mut();
                match &mut *player {
                    Some(player) => player.poll_next(cx),
                    None => Poll::Pending,
                }
            },
            |cmd| {
                if let Some(player) = &*self.player.borrow() {
                    match cmd {
                        Queued::Play => player.play(),
                        Queued::Preload => player.preload(),
                        Queued::Pause => player.pause(),
                        Queued::Seek(position) => player.seek(position),
                    }
                }
            },
        );
    }

    fn apply_event(&self, event: AudioEvent) {
        if self.closed.get() || self.stream_ended.get() {
            return;
        }
        let unsent_play = self.has_unsent_play();
        let queued_pause = self.has_queued_pause();
        match event {
            AudioEvent::Load { duration } => {
                *self.last_error.borrow_mut() = None;
                self.error_surfaced.set(false);
                self.duration.set(Some(duration));
                self.post(
                    AudioPlayerEvent::Load,
                    Payload::Load(AudioLoad {
                        duration: State::seconds(Some(duration)),
                    }),
                );
            }
            AudioEvent::Playing => {
                *self.last_error.borrow_mut() = None;
                self.error_surfaced.set(false);
                if self.pending_pauses.get() == 0 {
                    self.backend_unpaused.set(true);
                    if !self.sent_play_active.get()
                        && !unsent_play
                        && (self.state() != AudioPlayerState::Paused
                            || self.zombie_play_possible.get())
                    {
                        self.backend_playing.set(true);
                        self.backend_buffering.set(false);
                        self.sent_play_active.set(true);
                        {
                            let mut q = self.queued.borrow_mut();
                            if !q.contains(&Queued::Pause) {
                                q.push(Queued::Pause);
                            }
                        }
                        self.wake_task();
                    } else {
                        self.backend_playing.set(true);
                        self.backend_buffering.set(false);
                        self.sent_play_active.set(true);
                        if !queued_pause {
                            self.zombie_play_possible.set(false);
                            self.os_paused.set(false);
                            self.queued
                                .borrow_mut()
                                .retain(|q| !matches!(q, Queued::Play));
                            self.state.set(Some(AudioPlayerState::Playing));
                            self.settle(Ok(()));
                        }
                    }
                }
            }
            AudioEvent::Paused => {
                let pending = self.pending_pauses.get();
                if pending > 0 {
                    self.release_pending_pause(pending);
                    if pending == 1 {
                        self.zombie_play_possible.set(false);
                        if !((unsent_play && self.dispatched_load.get()) || queued_pause) {
                            self.surface_last_error();
                        }
                    }
                } else {
                    self.backend_unpaused.set(false);
                    self.zombie_play_possible.set(false);
                    self.backend_playing.set(false);
                    self.backend_buffering.set(false);
                    self.sent_play_active.set(false);
                    if !unsent_play && !queued_pause {
                        self.os_paused.set(true);
                        self.state.set(Some(AudioPlayerState::Paused));
                        self.settle(Err(play_aborted()));
                    }
                }
            }
            AudioEvent::Progress { position, duration } => {
                self.position.set(position);
                if duration.is_some() {
                    self.duration.set(Some(duration));
                }
                self.post(
                    AudioPlayerEvent::Progress,
                    Payload::Progress(AudioProgress {
                        current_time: position.as_secs_f64(),
                        duration: State::seconds(self.duration.get()),
                    }),
                );
            }
            AudioEvent::Buffer { buffering } => {
                if self.pending_pauses.get() == 0 {
                    self.backend_buffering.set(buffering);
                    if !queued_pause {
                        // Waiting for data while playing is loading; playing
                        // again once it came.
                        match (buffering, self.state()) {
                            (true, AudioPlayerState::Playing) => {
                                self.state.set(Some(AudioPlayerState::Loading));
                            }
                            (false, AudioPlayerState::Loading) if self.backend_playing.get() => {
                                self.zombie_play_possible.set(false);
                                self.os_paused.set(false);
                                self.queued
                                    .borrow_mut()
                                    .retain(|q| !matches!(q, Queued::Play));
                                self.state.set(Some(AudioPlayerState::Playing));
                                self.settle(Ok(()));
                            }
                            _ => {}
                        }
                    }
                }
                self.post(
                    AudioPlayerEvent::Buffer,
                    Payload::Buffer(AudioBuffering { buffering }),
                );
            }
            AudioEvent::Ended => {
                *self.last_error.borrow_mut() = None;
                self.error_surfaced.set(false);
                if self.pending_pauses.get() == 0 {
                    self.zombie_play_possible.set(false);
                    self.backend_playing.set(false);
                    self.backend_buffering.set(false);
                    self.sent_play_active.set(false);
                    if !unsent_play && !queued_pause {
                        self.os_paused.set(false);
                        self.state.set(Some(AudioPlayerState::Ended));
                        if let Some(Some(duration)) = self.duration.get() {
                            self.position.set(duration);
                        }
                        self.settle(Ok(()));
                        self.post(AudioPlayerEvent::End, Payload::End);
                    }
                }
            }
            AudioEvent::Failed { error, message } => {
                *self.last_error.borrow_mut() = Some((error, message));
                self.error_surfaced.set(false);
                if self.pending_pauses.get() == 0 {
                    if self.sent_play_active.get() {
                        self.zombie_play_possible.set(true);
                    }
                    self.backend_playing.set(false);
                    self.backend_buffering.set(false);
                    self.sent_play_active.set(false);
                    if !((unsent_play && self.dispatched_load.get()) || queued_pause) {
                        self.surface_last_error();
                    }
                }
            }
            _ => {}
        }
    }

    fn set(&self, settings: PlayerSettings) {
        self.settings.set(settings);
        if let Some(player) = &*self.player.borrow() {
            player.set_settings(settings);
        }
    }

    fn settle(&self, result: Result<(), JsError>) {
        for wait in self.plays.take() {
            let waker = {
                let mut wait = wait.borrow_mut();
                wait.0 = Some(result.clone());
                wait.1.take()
            };
            if let Some(waker) = waker {
                waker.wake();
            }
        }
    }

    /// Stops and frees the player; its listeners go, and `play()`s waiting
    /// reject.
    fn close(&self) {
        if self.closed.replace(true) {
            return;
        }
        let player = self.player.borrow_mut().take();
        drop(player);
        let waker = self.task_waker.take();
        self.queued.borrow_mut().clear();
        self.listeners.take();
        self.backend_unpaused.set(false);
        self.zombie_play_possible.set(false);
        self.os_paused.set(false);
        self.stream_ended.set(false);
        *self.last_error.borrow_mut() = None;
        self.error_surfaced.set(false);
        self.backend_playing.set(false);
        self.backend_buffering.set(false);
        self.sent_play_active.set(false);
        self.dispatched_load.set(false);
        self.pending_pauses.set(0);
        self.state.set(Some(AudioPlayerState::Idle));
        self.settle(Err(JsError::Error("the player was closed".into())));
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    fn seconds(duration: Option<Option<Duration>>) -> f64 {
        match duration {
            None => f64::NAN,
            Some(None) => f64::INFINITY,
            Some(Some(d)) => d.as_secs_f64(),
        }
    }
}

/// Opens the core's player and follows its events until it closes.
async fn run(state: Rc<State>, cleanup: Cleanup) {
    if !state.closed.get() {
        let player =
            crate::element::audio_player_with(&state.src, state.settings.get(), state.blob.take());
        *state.player.borrow_mut() = Some(player);
        std::future::poll_fn(|cx| {
            {
                let mut slot = state.task_waker.borrow_mut();
                if !slot.as_ref().is_some_and(|w| w.will_wake(cx.waker())) {
                    *slot = Some(cx.waker().clone());
                }
            }
            loop {
                if state.closed.get() || state.stream_ended.get() {
                    return Poll::Ready(());
                }
                let next = {
                    let mut player = state.player.borrow_mut();
                    match &mut *player {
                        Some(player) => player.poll_next(cx),
                        None => Poll::Ready(None),
                    }
                };
                match next {
                    Poll::Ready(Some(event)) => {
                        state.apply_event(event);
                    }
                    Poll::Ready(None) => {
                        state.finish_stream_eof();
                        return Poll::Ready(());
                    }
                    Poll::Pending => {
                        if state.queued.borrow().is_empty() || state.pending_pauses.get() > 0 {
                            return Poll::Pending;
                        }
                        state.flush_queued(cx);
                    }
                }
            }
        })
        .await;
    }
    state.task_waker.take();
    // An owner that lives long must not collect one cleanup per player.
    cleanup.release();
}

/// A player of long audio, streamed from its source as it plays: music,
/// voice messages, recordings. Nothing loads until `play()` or
/// `preload()`. Stops and frees what plays it with `dispose()`, or when
/// what made it goes (a component): keep it while it plays.
#[class]
pub(crate) struct AudioPlayer {
    state: Rc<State>,
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.state.close();
    }
}

#[class]
impl AudioPlayer {
    /// A player of `src` (a bundled asset's path, `file:`, `data:`, `blob:`,
    /// or an `http(s)` URL `network` grants). Throws `ERR_ACCESS_DENIED`
    /// when the `audio` capability (or `network`, for a remote source) is
    /// not granted, a `RangeError` for a volume or rate out of range.
    pub(crate) fn new(
        src: PlayerSource,
        options: Option<AudioPlayerOptions>,
        sys: System,
        cx: CallCx<'_>,
    ) -> Result<Self, JsError> {
        let options = options.unwrap_or_default();
        let settings = PlayerSettings {
            volume: volume(options.volume)?,
            rate: rate(options.rate)?,
            looped: options.r#loop.unwrap_or(false),
        };
        let PlayerSource { src, blob } = src;
        granted(&sys, &src)?;
        let state = Rc::new(State {
            src,
            blob: RefCell::new(blob),
            settings: Cell::new(settings),
            given: Cell::new((options.volume.unwrap_or(1.0), options.rate.unwrap_or(1.0))),
            ..State::default()
        });
        let cleanup = cx.on_cleanup({
            let state = Rc::downgrade(&state);
            move || {
                if let Some(state) = state.upgrade() {
                    state.close();
                }
            }
        });
        cx.start(run(state.clone(), cleanup));
        Ok(AudioPlayer { state })
    }

    /// Resolves with whether sound plays here (`Sound.available()`).
    pub(crate) fn available() -> Later<bool> {
        Later::new(async { Ok::<_, JsError>(crate::element::audio_available().await) })
    }

    /// Calls `listener` in JS's next turn: `load` once it knows its
    /// duration; `progress` about 4 times a second while it plays, and
    /// after a seek; `buffer` when it starts or stops waiting for data;
    /// `end` when it played to its end (never while it loops); `error`
    /// when it failed, with a `code` (`not-allowed`, `network`, `decode`,
    /// `not-supported`, `unavailable`, `failed`). Returns a function that
    /// stops it; it also stops when what called `on` goes (a component).
    #[overload(fn(event: AudioLoadEvent, #[args(load)] listener: Callback<AudioLoad>) -> Stop)]
    #[overload(fn(event: AudioProgressEvent, #[args(progress)] listener: Callback<AudioProgress>) -> Stop)]
    #[overload(fn(event: AudioBufferEvent, #[args(buffer)] listener: Callback<AudioBuffering>) -> Stop)]
    #[overload(fn(event: AudioEndEvent, listener: Callback<()>) -> Stop)]
    #[overload(fn(event: AudioErrorEvent, #[args(error)] listener: Callback<AudioErrorInfo>) -> Stop)]
    pub(crate) fn on(
        &self,
        event: AudioPlayerEvent,
        #[args(payload)] listener: Callback<Payload>,
    ) -> Result<Stop, JsError> {
        if self.state.closed.get() {
            return Ok(Stop::new(|| {}));
        }
        let id = self.state.next_listener.get();
        self.state.next_listener.set(id.wrapping_add(1));
        let mut listeners = self.state.listeners.borrow_mut();
        let list = &mut listeners[event as usize];
        if list.len() >= MAX_LISTENERS {
            return Err(JsError::Error(format!(
                "a player takes at most {MAX_LISTENERS} listeners per event"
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

    /// Plays from where it is, loading first if needed; resolves once it
    /// plays. Rejects as `error` reports when it fails (on the web, with
    /// `code` `"not-allowed"` before the user's first gesture), and when
    /// the player is disposed first.
    pub(crate) fn play(&self) -> Later<()> {
        let wait: PlayWait = Rc::default();
        if self
            .state
            .begin_play_with(wait.clone(), || self.state.sync())
        {
            self.state.wake_task();
        }
        Later::new(std::future::poll_fn(move |cx| {
            let mut wait = wait.borrow_mut();
            match wait.0.take() {
                Some(result) => Poll::Ready(result),
                None => {
                    wait.1 = Some(cx.waker().clone());
                    Poll::Pending
                }
            }
        }))
    }

    /// Starts loading without playing, so the first `play()` starts at
    /// once.
    pub(crate) fn preload(&self) {
        if self.state.queue_preload() {
            self.state.wake_task();
        }
    }

    /// Pauses.
    pub(crate) fn pause(&self) {
        if self.state.pause_turn_with(|| self.state.sync()) {
            self.state.wake_task();
        }
    }

    /// Moves to `seconds` (past the end: the end). Throws a `RangeError`
    /// for a negative, non-finite or unrepresentable time.
    pub(crate) fn seek(&self, seconds: f64) -> Result<(), JsError> {
        // `try_`: a finite time can still be too large for a `Duration`
        // (`seek(1e30)`), which `from_secs_f64` panics on.
        let Ok(position) = Duration::try_from_secs_f64(seconds) else {
            return Err(JsError::Range(format!(
                "`seek` takes a time of 0 seconds or more, not {seconds}"
            )));
        };
        self.state.sync();
        if self.state.closed.get() || self.state.stream_ended.get() {
            return Ok(());
        }
        self.state.position.set(position);
        {
            let mut q = self.state.queued.borrow_mut();
            q.retain(|cmd| !matches!(cmd, Queued::Seek(_)));
            q.push(Queued::Seek(position));
        }
        self.state.wake_task();
        Ok(())
    }

    /// Its volume, from 0 (silent) to 1 (as recorded). Setting it out of
    /// range throws a `RangeError`.
    #[getter]
    pub(crate) fn volume(&self) -> f64 {
        self.state.given.get().0
    }

    #[setter]
    pub(crate) fn set_volume(&self, value: f64) -> Result<(), JsError> {
        let settings = PlayerSettings {
            volume: volume(Some(value))?,
            ..self.state.settings.get()
        };
        self.state.given.set((value, self.state.given.get().1));
        self.state.set(settings);
        Ok(())
    }

    /// Its rate, from 0.5 to 2 (the pitch kept where the platform can).
    /// Setting it out of range throws a `RangeError`.
    #[getter]
    pub(crate) fn rate(&self) -> f64 {
        self.state.given.get().1
    }

    #[setter]
    pub(crate) fn set_rate(&self, value: f64) -> Result<(), JsError> {
        let settings = PlayerSettings {
            rate: rate(Some(value))?,
            ..self.state.settings.get()
        };
        self.state.given.set((self.state.given.get().0, value));
        self.state.set(settings);
        Ok(())
    }

    /// Whether it starts again at its end (without `end`).
    #[getter]
    pub(crate) fn r#loop(&self) -> bool {
        self.state.settings.get().looped
    }

    #[setter]
    pub(crate) fn set_loop(&self, value: bool) {
        let settings = PlayerSettings {
            looped: value,
            ..self.state.settings.get()
        };
        self.state.set(settings);
    }

    /// Its position, in seconds (the last `progress`'s, or a seek's).
    #[getter]
    pub(crate) fn current_time(&self) -> f64 {
        self.state.sync();
        self.state.position.get().as_secs_f64()
    }

    /// Its duration, in seconds: `NaN` until `load`, `Infinity` for a live
    /// stream.
    #[getter]
    pub(crate) fn duration(&self) -> f64 {
        self.state.sync();
        State::seconds(self.state.duration.get())
    }

    /// `"idle"`, `"loading"`, `"playing"`, `"paused"` or `"ended"`.
    #[getter]
    pub(crate) fn state(&self) -> AudioPlayerState {
        self.state.sync();
        self.state.state()
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::VecDeque,
        rc::Rc,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        task::{Poll, Wake, Waker},
        time::Duration,
    };

    use super::{
        AudioError, AudioEvent, AudioFailure, AudioPlayerState, JsError, PlayWait, Queued, State,
        permission_of,
    };

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Outcome {
        Ok,
        Abort,
        Failed,
    }

    fn classify(err: &JsError) -> Outcome {
        match err {
            JsError::Fields(fields)
                if fields.field("name").and_then(|v| v.as_str()) == Some("AbortError")
                    && fields.field("code").and_then(|v| v.as_str()) == Some("ABORT_ERR") =>
            {
                Outcome::Abort
            }
            _ => Outcome::Failed,
        }
    }

    fn is_abort_error(err: &JsError) -> bool {
        classify(err) == Outcome::Abort
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum BackendKind {
        NativeAsync,
        AndroidOrHeadless,
        Web,
    }

    struct CountWake(Arc<AtomicUsize>);

    impl Wake for CountWake {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn count_waker() -> (Waker, Arc<AtomicUsize>) {
        let count = Arc::new(AtomicUsize::new(0));
        (Waker::from(Arc::new(CountWake(count.clone()))), count)
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Op {
        JsPlay,
        JsPause,
        JsPreload,
        JsSeek,
        CommitJsTurn,
        PollEvent,
        PollNonBuf,
        BeLoad,
        BePlay,
        BePrepare,
        BeEnd,
        BeFail,
        BeFailClose,
        BeOsPause,
        BeOsResume,
        BeBufStart,
        BeBufEnd,
        BeStepCmd,
    }

    struct ModelBackend {
        kind: BackendKind,
        always_acks_pause: bool,
        emit_dup_playing: bool,
        emits_buffering_on_load: bool,
        opened: bool,
        loaded: bool,
        failed: bool,
        non_retryable: bool,
        closed: bool,
        buffering: bool,
        playing: bool,
        wants_play: bool,
        unpaused: bool,
        cmd_queue: VecDeque<Vec<Queued>>,
        inbox: VecDeque<AudioEvent>,
    }

    impl ModelBackend {
        fn new(kind: BackendKind) -> Self {
            match kind {
                BackendKind::NativeAsync => Self {
                    kind,
                    always_acks_pause: false,
                    emit_dup_playing: true,
                    emits_buffering_on_load: true,
                    opened: false,
                    loaded: false,
                    failed: false,
                    non_retryable: false,
                    closed: false,
                    buffering: false,
                    playing: false,
                    wants_play: false,
                    unpaused: false,
                    cmd_queue: VecDeque::new(),
                    inbox: VecDeque::new(),
                },
                BackendKind::AndroidOrHeadless => Self {
                    kind,
                    always_acks_pause: false,
                    emit_dup_playing: false,
                    emits_buffering_on_load: false,
                    opened: false,
                    loaded: false,
                    failed: false,
                    non_retryable: false,
                    closed: false,
                    buffering: false,
                    playing: false,
                    wants_play: false,
                    unpaused: false,
                    cmd_queue: VecDeque::new(),
                    inbox: VecDeque::new(),
                },
                BackendKind::Web => Self {
                    kind,
                    always_acks_pause: true,
                    emit_dup_playing: true,
                    emits_buffering_on_load: false,
                    opened: false,
                    loaded: false,
                    failed: false,
                    non_retryable: false,
                    closed: false,
                    buffering: false,
                    playing: false,
                    wants_play: false,
                    unpaused: false,
                    cmd_queue: VecDeque::new(),
                    inbox: VecDeque::new(),
                },
            }
        }

        fn poll_event(&mut self) -> Poll<Option<AudioEvent>> {
            if let Some(ev) = self.inbox.pop_front() {
                Poll::Ready(Some(ev))
            } else if self.closed {
                Poll::Ready(None)
            } else {
                Poll::Pending
            }
        }

        fn apply_batch(&mut self, batch: Vec<Queued>) {
            if self.kind == BackendKind::Web
                && !self.closed
                && self.loaded
                && !self.failed
                && let (Some(pause_i), Some(play_i)) = (
                    batch.iter().position(|c| matches!(c, Queued::Pause)),
                    batch.iter().position(|c| matches!(c, Queued::Play)),
                )
                && pause_i < play_i
            {
                // Web's HTMLMediaElement microtask-before-macrotask ordering when
                // `pause()` and `play()` execute in one batch on a loaded element:
                // `play()` resolves (`Playing`) before `pause()`'s queued task
                // fires (`Paused`).
                self.unpaused = true;
                self.wants_play = false;
                self.set_buffering(false);
                self.playing = true;
                self.inbox.push_back(AudioEvent::Playing);
                self.inbox.push_back(AudioEvent::Paused);
                return;
            }
            for cmd in batch {
                match cmd {
                    Queued::Play => self.resume(),
                    Queued::Preload => self.preload(),
                    Queued::Pause => self.pause(),
                    Queued::Seek(_) => {}
                }
            }
        }

        fn step_cmd(&mut self) -> bool {
            if let Some(batch) = self.cmd_queue.pop_front() {
                self.apply_batch(batch);
                true
            } else {
                false
            }
        }

        fn drain_cmds(&mut self) {
            while self.step_cmd() {}
        }

        fn set_buffering(&mut self, buffering: bool) {
            if self.buffering != buffering {
                self.buffering = buffering;
                self.inbox.push_back(AudioEvent::Buffer { buffering });
            }
        }

        fn preload(&mut self) {
            if self.closed {
                return;
            }
            self.opened = true;
        }

        fn resume(&mut self) {
            if self.closed {
                return;
            }
            self.unpaused = true;
            if self.non_retryable {
                return;
            }
            self.opened = true;
            if self.failed {
                self.failed = false;
                self.loaded = false;
            }
            if self.loaded {
                self.wants_play = false;
                self.set_buffering(false);
                if !self.playing {
                    self.playing = true;
                    self.inbox.push_back(AudioEvent::Playing);
                } else if self.emit_dup_playing {
                    self.inbox.push_back(AudioEvent::Playing);
                }
            } else {
                self.wants_play = true;
                if self.emits_buffering_on_load {
                    self.set_buffering(true);
                }
            }
        }

        fn pause(&mut self) {
            if self.closed {
                return;
            }
            let was_unpaused = std::mem::replace(&mut self.unpaused, false);
            let was_active = self.playing || self.wants_play;
            self.playing = false;
            self.wants_play = false;
            self.set_buffering(false);
            if self.always_acks_pause || was_unpaused || was_active {
                self.inbox.push_back(AudioEvent::Paused);
            }
        }

        fn load_metadata(&mut self) {
            if self.closed || !self.opened || self.loaded || self.failed {
                return;
            }
            self.loaded = true;
            self.inbox.push_back(AudioEvent::Load {
                duration: Some(Duration::from_secs(10)),
            });
        }

        fn finish_start(&mut self) {
            if self.closed || !self.loaded || self.failed || !self.wants_play {
                return;
            }
            self.wants_play = false;
            self.set_buffering(false);
            self.playing = true;
            self.inbox.push_back(AudioEvent::Playing);
        }

        fn prepare_and_play(&mut self) {
            self.load_metadata();
            self.finish_start();
        }

        fn buffer_start(&mut self) {
            if !self.closed && self.playing {
                self.set_buffering(true);
            }
        }

        fn buffer_end(&mut self) {
            if !self.closed {
                self.set_buffering(false);
            }
        }

        fn unsolicited_os_pause(&mut self) {
            if !self.closed && (self.playing || self.wants_play) {
                self.unpaused = false;
                self.playing = false;
                self.wants_play = false;
                self.set_buffering(false);
                self.inbox.push_back(AudioEvent::Paused);
            }
        }

        fn os_resume(&mut self) {
            if !self.closed && self.loaded && !self.failed && !self.playing && !self.wants_play {
                self.unpaused = true;
                self.playing = true;
                self.inbox.push_back(AudioEvent::Playing);
            }
        }

        fn end(&mut self) {
            if !self.closed && self.playing {
                self.playing = false;
                self.set_buffering(false);
                self.inbox.push_back(AudioEvent::Ended);
            }
        }

        fn fail(&mut self) {
            if !self.closed
                && ((self.opened && !self.loaded && !self.failed) || (self.playing && !self.failed))
            {
                self.failed = true;
                self.playing = false;
                self.wants_play = false;
                self.set_buffering(false);
                self.inbox.push_back(AudioEvent::Failed {
                    error: AudioError::Network,
                    message: "network error".into(),
                });
            }
        }

        fn fail_and_close(&mut self) {
            if !self.closed {
                self.closed = true;
                self.failed = true;
                self.playing = false;
                self.wants_play = false;
                self.set_buffering(false);
                self.inbox.push_back(AudioEvent::Failed {
                    error: AudioError::Unavailable,
                    message: "nothing plays sound here".into(),
                });
            }
        }

        /// Models Linux (`file.is_none()`) / Apple (`url.is_none()`) failing
        /// synchronously during `Open` without closing the event sink, where a
        /// subsequent `Resume` emits nothing.
        fn open_fail_non_eof(&mut self) {
            if !self.closed {
                self.failed = true;
                self.non_retryable = true;
                self.playing = false;
                self.wants_play = false;
                self.set_buffering(false);
                self.inbox.push_back(AudioEvent::Failed {
                    error: AudioError::NotSupported,
                    message: "cannot resolve the source".into(),
                });
            }
        }
    }

    struct Harness {
        state: State,
        backend: ModelBackend,
        waits: Vec<PlayWait>,
        async_cmds: bool,
        saw_os_resume: bool,
        seek_tick: u64,
    }

    impl Harness {
        fn new(kind: BackendKind) -> Self {
            Self {
                state: State::default(),
                backend: ModelBackend::new(kind),
                waits: Vec::new(),
                async_cmds: false,
                saw_os_resume: false,
                seek_tick: 0,
            }
        }

        fn new_async_cmds(kind: BackendKind) -> Self {
            Self {
                state: State::default(),
                backend: ModelBackend::new(kind),
                waits: Vec::new(),
                async_cmds: true,
                saw_os_resume: false,
                seek_tick: 0,
            }
        }

        fn queue_seek(&mut self) {
            let backend = &mut self.backend;
            self.state.sync_with(|| backend.poll_event());
            if self.state.closed.get() || self.state.stream_ended.get() {
                return;
            }
            self.seek_tick += 1;
            let pos = Duration::from_secs(self.seek_tick % 10);
            self.state.position.set(pos);
            let mut q = self.state.queued.borrow_mut();
            q.retain(|cmd| !matches!(cmd, Queued::Seek(_)));
            q.push(Queued::Seek(pos));
        }

        fn commit_js_turn(&mut self) {
            let ack = self.backend.always_acks_pause;
            let backend = &mut self.backend;
            // Mirror `run()`'s exact loop: drain all pending backend events (or
            // EOF) first, then flush queued commands only when `pending_pauses == 0`.
            self.state.sync_with(|| backend.poll_event());
            if self.state.closed.get()
                || self.state.stream_ended.get()
                || self.state.queued.borrow().is_empty()
                || self.state.pending_pauses.get() > 0
            {
                return;
            }
            let mut dispatched = Vec::new();
            self.state.flush_queued_with(
                ack,
                || backend.poll_event(),
                |cmd| {
                    match cmd {
                        Queued::Play | Queued::Preload => {
                            assert_eq!(
                                self.state.pending_pauses.get(),
                                0,
                                "must not dispatch {cmd:?} while pending_pauses > 0"
                            );
                        }
                        Queued::Pause => {
                            assert!(
                                self.state.pending_pauses.get() <= 1,
                                "pending_pauses must stay <= 1 when dispatching Pause (got {})",
                                self.state.pending_pauses.get()
                            );
                        }
                        Queued::Seek(_) => {}
                    }
                    dispatched.push(cmd);
                },
            );
            if dispatched.is_empty() {
                return;
            }
            if self.async_cmds {
                backend.cmd_queue.push_back(dispatched);
            } else {
                backend.apply_batch(dispatched);
            }
        }

        fn step(&mut self, op: Op, commit_before_backend: bool) {
            match op {
                Op::JsPlay => {
                    let backend = &mut self.backend;
                    let wait: PlayWait = Rc::default();
                    self.state.begin_play_with(wait.clone(), || {
                        self.state.sync_with(|| backend.poll_event());
                    });
                    self.waits.push(wait);
                }
                Op::JsPause => {
                    let backend = &mut self.backend;
                    self.state.pause_turn_with(|| {
                        self.state.sync_with(|| backend.poll_event());
                    });
                }
                Op::JsPreload => {
                    let _ = self.state.queue_preload();
                }
                Op::JsSeek => {
                    self.queue_seek();
                }
                Op::CommitJsTurn => self.commit_js_turn(),
                Op::PollEvent => match self.backend.poll_event() {
                    Poll::Ready(Some(ev)) => self.state.apply_event(ev),
                    Poll::Ready(None) => self.state.finish_stream_eof(),
                    Poll::Pending => {}
                },
                Op::PollNonBuf => loop {
                    match self.backend.poll_event() {
                        Poll::Ready(Some(ev)) => {
                            let is_buf = matches!(ev, AudioEvent::Buffer { .. });
                            self.state.apply_event(ev);
                            if !is_buf {
                                break;
                            }
                        }
                        Poll::Ready(None) => {
                            self.state.finish_stream_eof();
                            break;
                        }
                        Poll::Pending => break,
                    }
                },
                Op::BeStepCmd => {
                    self.backend.step_cmd();
                }
                Op::BeLoad => {
                    if commit_before_backend {
                        self.commit_js_turn();
                    }
                    self.backend.load_metadata();
                }
                Op::BePlay => {
                    if commit_before_backend {
                        self.commit_js_turn();
                    }
                    self.backend.finish_start();
                }
                Op::BePrepare => {
                    if commit_before_backend {
                        self.commit_js_turn();
                    }
                    self.backend.prepare_and_play();
                }
                Op::BeEnd => {
                    if commit_before_backend {
                        self.commit_js_turn();
                    }
                    self.backend.end();
                }
                Op::BeFail => {
                    if commit_before_backend {
                        self.commit_js_turn();
                    }
                    self.backend.fail();
                }
                Op::BeFailClose => {
                    if commit_before_backend {
                        self.commit_js_turn();
                    }
                    self.backend.fail_and_close();
                }
                Op::BeOsPause => {
                    if commit_before_backend {
                        self.commit_js_turn();
                    }
                    self.backend.unsolicited_os_pause();
                }
                Op::BeOsResume => {
                    if commit_before_backend {
                        self.commit_js_turn();
                    }
                    if !self.backend.closed
                        && self.backend.loaded
                        && !self.backend.failed
                        && !self.backend.playing
                        && !self.backend.wants_play
                    {
                        self.saw_os_resume = true;
                    }
                    self.backend.os_resume();
                }
                Op::BeBufStart => {
                    if commit_before_backend {
                        self.commit_js_turn();
                    }
                    self.backend.buffer_start();
                }
                Op::BeBufEnd => {
                    if commit_before_backend {
                        self.commit_js_turn();
                    }
                    self.backend.buffer_end();
                }
            }
            assert!(
                self.state.pending_pauses.get() <= 1,
                "pending_pauses must remain bounded to 0 | 1 (got {}) after {op:?}",
                self.state.pending_pauses.get()
            );
            {
                let q = self.state.queued.borrow();
                assert!(
                    q.len() <= 3,
                    "queued len must remain <= 3 (got {}) after {op:?}",
                    q.len()
                );
                assert!(
                    !(q.contains(&Queued::Pause) && q.contains(&Queued::Play)),
                    "queued must never contain both Pause and Play ({q:?}) after {op:?}"
                );
                assert!(
                    !(q.contains(&Queued::Preload) && q.contains(&Queued::Play)),
                    "queued must never contain both Preload and Play ({q:?}) after {op:?}"
                );
            }
        }

        fn drain(&mut self) {
            for _ in 0..32 {
                self.backend.drain_cmds();
                self.commit_js_turn();
                self.backend.drain_cmds();
                self.backend.prepare_and_play();
                self.backend.buffer_end();
                let backend = &mut self.backend;
                self.state.sync_with(|| backend.poll_event());
                if self.backend.cmd_queue.is_empty()
                    && self.backend.inbox.is_empty()
                    && self.state.queued.borrow().is_empty()
                    && (!self.backend.closed || self.state.stream_ended.get())
                {
                    break;
                }
            }
        }

        fn outcomes(&self) -> Vec<Outcome> {
            self.waits
                .iter()
                .map(
                    |w| match w.borrow().0.as_ref().expect("play() must settle") {
                        Ok(()) => Outcome::Ok,
                        Err(err) => classify(err),
                    },
                )
                .collect()
        }
    }

    fn assert_sound(label: &str, trace: &[Op], h: &Harness) {
        assert_eq!(
            h.state.pending_pauses.get(),
            0,
            "{label}: pending_pauses != 0 on trace {trace:?}"
        );
        assert!(
            h.state.plays.borrow().is_empty(),
            "{label}: leaked plays on trace {trace:?}"
        );
        assert!(
            h.state.queued.borrow().is_empty(),
            "{label}: leftover queued commands on trace {trace:?}"
        );
        let outcomes = h.outcomes();
        if h.state.state() == AudioPlayerState::Playing && !h.saw_os_resume {
            assert_eq!(
                outcomes.last(),
                Some(&Outcome::Ok),
                "{label}: state is Playing without BeOsResume but last play() did not resolve Ok ({outcomes:?}) on trace {trace:?}"
            );
        }
    }

    fn assert_pair_converged(label: &str, trace: &[Op], a: &Harness, b: &Harness) {
        assert_sound(label, trace, a);
        assert_sound(label, trace, b);
        assert_eq!(
            a.state.state(),
            b.state.state(),
            "{label}: state mismatch on trace {trace:?}"
        );
        assert_eq!(
            a.outcomes(),
            b.outcomes(),
            "{label}: play outcomes mismatch on trace {trace:?}"
        );
        assert_eq!(
            *a.state.posted_errors.borrow(),
            *b.state.posted_errors.borrow(),
            "{label}: posted_errors mismatch on trace {trace:?}"
        );
    }

    /// A refusal names the capability that would grant it, never one read
    /// from the app's text in its message.
    #[test]
    fn refusals_name_the_capability_that_grants_them() {
        let refused = |capability, message: &str| AudioFailure::refused(capability, message);
        assert_eq!(
            permission_of(&refused(
                "network",
                "`https://x/capabilities.fs` is not granted"
            )),
            "network"
        );
        assert_eq!(
            permission_of(&refused("fs", "`/a/network.wav` is not granted")),
            "fs"
        );
        assert_eq!(
            permission_of(&refused("audio", "sound is not granted")),
            "audio"
        );
        // A player's, as the core words it.
        let player = |message: &str| AudioFailure {
            error: AudioError::NotAllowed,
            message: message.into(),
            permission: None,
        };
        for (capability, expected) in [("fs", "fs"), ("network", "network")] {
            let message = format!("{}{capability}", crate::core::SOURCE_NOT_GRANTED);
            assert_eq!(permission_of(&player(&message)), expected);
        }
        assert_eq!(permission_of(&player("sound is not granted")), "audio");
    }

    fn poll_deque(q: &mut VecDeque<AudioEvent>) -> Poll<Option<AudioEvent>> {
        match q.pop_front() {
            Some(ev) => Poll::Ready(Some(ev)),
            None => Poll::Pending,
        }
    }

    fn err_code(err: &JsError) -> Option<&str> {
        match err {
            JsError::Fields(fields) => fields.field("code").and_then(|v| v.as_str()),
            _ => None,
        }
    }

    #[test]
    fn pre_open_pause_coalesces_play_without_pending_pauses() {
        let state = State::default();
        let w1: PlayWait = Rc::default();
        assert!(state.begin_play_with(w1.clone(), || {}));
        assert_eq!(state.state(), AudioPlayerState::Loading);

        assert!(state.pause_turn_with(|| {}));
        assert_eq!(state.state(), AudioPlayerState::Paused);
        assert_eq!(state.pending_pauses.get(), 0);
        assert_eq!(*state.queued.borrow(), vec![Queued::Preload]);
        assert!(is_abort_error(
            w1.borrow().0.as_ref().unwrap().as_ref().unwrap_err()
        ));

        // Second pause while already paused is a no-op.
        assert!(!state.pause_turn_with(|| {}));
        assert_eq!(*state.queued.borrow(), vec![Queued::Preload]);

        // Re-playing before open strips redundant Preload and queues Play.
        let w2: PlayWait = Rc::default();
        assert!(state.begin_play_with(w2.clone(), || {}));
        assert_eq!(*state.queued.borrow(), vec![Queued::Play]);
        assert!(w2.borrow().0.is_none());

        // Pausing again before open coalesces Play back into a single Preload.
        assert!(state.pause_turn_with(|| {}));
        assert_eq!(*state.queued.borrow(), vec![Queued::Preload]);
        assert!(is_abort_error(
            w2.borrow().0.as_ref().unwrap().as_ref().unwrap_err()
        ));

        // Non-adjacent Preload across Seek is deduplicated to a single Preload.
        let w3: PlayWait = Rc::default();
        state
            .queued
            .borrow_mut()
            .push(Queued::Seek(Duration::from_secs(3)));
        state.state.set(Some(AudioPlayerState::Loading));
        state.plays.borrow_mut().push(w3.clone());
        state.queued.borrow_mut().push(Queued::Play);
        assert!(state.pause_turn_with(|| {}));
        assert_eq!(
            *state.queued.borrow(),
            vec![Queued::Preload, Queued::Seek(Duration::from_secs(3))]
        );
        assert!(is_abort_error(
            w3.borrow().0.as_ref().unwrap().as_ref().unwrap_err()
        ));
    }

    #[test]
    fn sync_handles_unopened_closed_and_drains_until_close() {
        let state = State::default();
        // Before `run()` stores a waker, `sync()` is a safe no-op.
        state.sync();
        assert_eq!(state.state(), AudioPlayerState::Idle);

        let w1: PlayWait = Rc::default();
        assert!(state.begin_play_with(w1.clone(), || {}));
        state.flush_queued_with(false, || Poll::Pending, |_| {});
        let mut queued = VecDeque::from([
            AudioEvent::Load {
                duration: Some(Duration::from_secs(12)),
            },
            AudioEvent::Playing,
        ]);
        state.sync_with(|| poll_deque(&mut queued));
        assert_eq!(state.state(), AudioPlayerState::Playing);
        assert_eq!(state.duration.get(), Some(Some(Duration::from_secs(12))));
        assert!(matches!(w1.borrow().0, Some(Ok(()))));
        assert!(queued.is_empty());

        // Closing takes and wakes `task_waker`, transitions to `Idle`, and
        // makes further `sync()` / `sync_with()` calls no-ops without consuming
        // events.
        let (waker, wakes) = count_waker();
        *state.task_waker.borrow_mut() = Some(waker);
        state.close();
        assert!(state.task_waker.borrow().is_none());
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        state.close();
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        state.sync();
        let mut after_close = VecDeque::from([AudioEvent::Playing]);
        state.sync_with(|| poll_deque(&mut after_close));
        assert_eq!(after_close.len(), 1);
        assert_eq!(state.state(), AudioPlayerState::Idle);
    }

    #[test]
    fn open_failure_and_eof_settle_pending_and_future_plays() {
        // 1. Pre-open play() followed by Failed(Unavailable) + EOF:
        //    play() rejects with ERR_FEATURE_UNAVAILABLE_ON_PLATFORM, error
        //    fires once, state == Idle, and a second play() rejects immediately
        //    with ERR_FEATURE_UNAVAILABLE_ON_PLATFORM without hanging.
        {
            let state = State::default();
            let w1: PlayWait = Rc::default();
            assert!(state.begin_play_with(w1.clone(), || {}));
            assert_eq!(state.state(), AudioPlayerState::Loading);

            let mut polls = VecDeque::from([
                Poll::Ready(Some(AudioEvent::Failed {
                    error: AudioError::Unavailable,
                    message: "nothing plays sound here".into(),
                })),
                Poll::Ready(None),
            ]);
            state.sync_with(|| polls.pop_front().unwrap_or(Poll::Pending));
            assert!(state.stream_ended.get());
            assert_eq!(state.state(), AudioPlayerState::Idle);
            assert_eq!(
                err_code(w1.borrow().0.as_ref().unwrap().as_ref().unwrap_err()),
                Some(super::codes::UNAVAILABLE)
            );
            assert_eq!(*state.posted_errors.borrow(), vec!["unavailable"]);

            let w2: PlayWait = Rc::default();
            assert!(!state.begin_play_with(w2.clone(), || {}));
            assert_eq!(
                err_code(w2.borrow().0.as_ref().unwrap().as_ref().unwrap_err()),
                Some(super::codes::UNAVAILABLE)
            );
            assert!(state.plays.borrow().is_empty());
            assert_eq!(*state.posted_errors.borrow(), vec!["unavailable"]);
        }

        // 2. Play_1 -> Pause_1 (pending_pauses == 1) -> Play_2 (queued)
        //    followed by Failed + EOF on both native and web:
        //    w1 = Abort, w2 = Failed, error fires once, state == Idle,
        //    pending_pauses == 0.
        for always_acks_pause in [false, true] {
            let state = State::default();
            let w1: PlayWait = Rc::default();
            assert!(state.begin_play_with(w1.clone(), || {}));
            state.flush_queued_with(always_acks_pause, || Poll::Pending, |_| {});
            assert!(state.pause_turn_with(|| {}));
            state.flush_queued_with(always_acks_pause, || Poll::Pending, |_| {});
            assert_eq!(state.pending_pauses.get(), 1);

            let w2: PlayWait = Rc::default();
            assert!(state.begin_play_with(w2.clone(), || {}));
            state.flush_queued_with(always_acks_pause, || Poll::Pending, |_| {});
            assert!(w2.borrow().0.is_none());

            let mut polls = VecDeque::from([
                Poll::Ready(Some(AudioEvent::Failed {
                    error: AudioError::Unavailable,
                    message: "nothing plays sound here".into(),
                })),
                Poll::Ready(None),
            ]);
            state.sync_with(|| polls.pop_front().unwrap_or(Poll::Pending));
            assert!(state.stream_ended.get());
            assert_eq!(state.pending_pauses.get(), 0);
            assert_eq!(state.state(), AudioPlayerState::Idle);
            assert!(is_abort_error(
                w1.borrow().0.as_ref().unwrap().as_ref().unwrap_err()
            ));
            assert_eq!(
                err_code(w2.borrow().0.as_ref().unwrap().as_ref().unwrap_err()),
                Some(super::codes::UNAVAILABLE)
            );
            assert_eq!(*state.posted_errors.borrow(), vec!["unavailable"]);
            assert!(state.plays.borrow().is_empty());
            assert!(state.queued.borrow().is_empty());
        }
    }

    #[test]
    fn open_failure_without_eof_settles_pre_open_play_without_deadlock() {
        // 1. Pre-open play() + Open emits Failed(NotSupported) without closing
        //    the sink (and Resume emits nothing): must immediately surface the
        //    failure, reject w1, strip unsent Play, and never dispatch Resume.
        for kind in [
            BackendKind::NativeAsync,
            BackendKind::AndroidOrHeadless,
            BackendKind::Web,
        ] {
            let mut h = Harness::new(kind);
            h.step(Op::JsPlay, false);
            assert_eq!(h.state.state(), AudioPlayerState::Loading, "{kind:?}");
            assert!(!h.state.dispatched_load.get(), "{kind:?}");

            h.backend.open_fail_non_eof();
            // Mirrors `run()` polling events before flushing queued commands.
            h.step(Op::CommitJsTurn, false);
            assert_sound("open-fail-non-eof", &[], &h);
            assert_eq!(h.state.state(), AudioPlayerState::Idle, "{kind:?}");
            assert_eq!(h.outcomes(), vec![Outcome::Failed], "{kind:?}");
            assert_eq!(
                *h.state.posted_errors.borrow(),
                vec!["not-supported"],
                "{kind:?}"
            );
            assert!(
                !h.state.dispatched_load.get(),
                "{kind:?}: must not dispatch dead Resume after Open-time failure"
            );
            assert!(!h.backend.unpaused, "{kind:?}");
        }

        // 2. Pre-open play() + pause() (coalesced to Queued::Preload) + Open
        //    emits Failed(NotSupported) without EOF: w1 aborts, Preload is
        //    stripped, error surfaces once, state == Idle, zero leaks.
        for kind in [
            BackendKind::NativeAsync,
            BackendKind::AndroidOrHeadless,
            BackendKind::Web,
        ] {
            let mut h = Harness::new(kind);
            h.step(Op::JsPlay, false);
            h.step(Op::JsPause, false);
            assert_eq!(*h.state.queued.borrow(), vec![Queued::Preload], "{kind:?}");

            h.backend.open_fail_non_eof();
            h.step(Op::CommitJsTurn, false);
            assert_sound("open-fail-non-eof-after-pause", &[], &h);
            assert_eq!(h.state.state(), AudioPlayerState::Idle, "{kind:?}");
            assert_eq!(h.outcomes(), vec![Outcome::Abort], "{kind:?}");
            assert_eq!(
                *h.state.posted_errors.borrow(),
                vec!["not-supported"],
                "{kind:?}"
            );
            assert!(!h.state.dispatched_load.get(), "{kind:?}");
        }
    }

    #[test]
    fn pre_load_os_pause_after_failed_play_pause_retry_does_not_deadlock() {
        // Regression for P0-1:
        // Play_1 -> BeFail (racing before Pause_1) -> Pause_1 -> Poll(Failed)
        // -> Pause_1 acks -> Play_2 flushes -> pre-Load BeOsPause must abort w2
        // and transition to Paused (never swallowing OS Paused or freezing in
        // Loading).
        for kind in [
            BackendKind::NativeAsync,
            BackendKind::AndroidOrHeadless,
            BackendKind::Web,
        ] {
            let mut h = Harness::new(kind);
            h.step(Op::JsPlay, false);
            h.step(Op::CommitJsTurn, false);
            h.step(Op::BeFail, false);
            // Pause races across threads before Failed is polled.
            assert!(h.state.pause_turn_with(|| {}), "{kind:?}");
            h.step(Op::CommitJsTurn, false); // Polls Failed (suppressed), flushes Pause_1 (pending_pauses == 1)
            assert_eq!(h.state.pending_pauses.get(), 1, "{kind:?}");
            h.step(Op::JsPlay, false); // Syncs Paused_1 (pending_pauses 1->0), queues Play_2
            h.step(Op::CommitJsTurn, false); // Flushes Play_2
            assert_eq!(h.state.pending_pauses.get(), 0, "{kind:?}");
            assert_eq!(h.state.state(), AudioPlayerState::Loading, "{kind:?}");
            assert!(h.waits[1].borrow().0.is_none(), "{kind:?}");
            assert!(h.backend.wants_play && !h.backend.loaded, "{kind:?}");

            // Unsolicited OS pause during pre-Load loading of Play_2.
            h.step(Op::BeOsPause, false);
            h.drain();
            assert_sound("p0-1", &[], &h);
            assert_eq!(h.state.state(), AudioPlayerState::Paused, "{kind:?}");
            assert_eq!(
                h.outcomes(),
                vec![Outcome::Abort, Outcome::Abort],
                "{kind:?}"
            );

            // Recovery Play_3 succeeds cleanly.
            h.step(Op::JsPlay, false);
            h.drain();
            assert_sound("p0-1-recovery", &[], &h);
            assert_eq!(h.state.state(), AudioPlayerState::Playing, "{kind:?}");
            assert_eq!(
                h.outcomes(),
                vec![Outcome::Abort, Outcome::Abort, Outcome::Ok],
                "{kind:?}"
            );
        }

        // Variant where Failed is polled while pending_pauses == 1 (async cmd queue):
        // Failed does NOT drop pending_pauses; Paused_1 arrives first, then Play_2
        // flushes, then pre-Load BeOsPause cleanly aborts w2.
        for kind in [
            BackendKind::NativeAsync,
            BackendKind::AndroidOrHeadless,
            BackendKind::Web,
        ] {
            let mut h2 = Harness::new_async_cmds(kind);
            h2.step(Op::JsPlay, false);
            h2.step(Op::CommitJsTurn, false);
            h2.step(Op::BeStepCmd, false); // Play_1 applied (wants_play=true, unpaused=true)
            h2.step(Op::JsPause, false);
            h2.step(Op::CommitJsTurn, false); // Pause_1 queued in cmd_queue, pending_pauses=1
            h2.step(Op::BeFail, false); // Failed enqueued while pending_pauses=1
            h2.step(Op::JsPlay, false); // w2 held in state.queued; sync polls Failed -> pending_pauses stays 1!
            assert_eq!(h2.state.pending_pauses.get(), 1, "{kind:?}");
            assert!(h2.state.has_unsent_play(), "{kind:?}");
            h2.step(Op::BeStepCmd, false); // Pause_1 applied -> emits Paused_1 (because unpaused stayed true!)
            h2.step(Op::CommitJsTurn, false); // polls Paused_1 -> pending_pauses 1->0 -> flushes Play_2
            h2.step(Op::BeStepCmd, false); // Play_2 applied (wants_play=true, !loaded)
            h2.step(Op::BeOsPause, false); // pre-Load OS pause on Play_2!
            h2.drain();
            assert_sound("p0-1-async", &[], &h2);
            assert_eq!(h2.state.state(), AudioPlayerState::Paused, "{kind:?}");
            assert_eq!(
                h2.outcomes(),
                vec![Outcome::Abort, Outcome::Abort],
                "{kind:?}"
            );
        }
    }

    #[test]
    fn pause_barrier_holds_across_failed_until_paused_ack_and_recovers() {
        // 1. P0-2 Trace A: Preload -> Play_1 -> Pause_1 -> Preload fails ->
        //    Poll(Failed) -> Play_2 stays held across Failed, then Play_1
        //    dequeues + emits metadata Load -> Pause_1 dequeues + emits Paused_1
        //    -> Play_2 flushes & resolves Ok (no spurious AbortError).
        for kind in [
            BackendKind::NativeAsync,
            BackendKind::AndroidOrHeadless,
            BackendKind::Web,
        ] {
            let mut h = Harness::new_async_cmds(kind);
            h.step(Op::JsPreload, false);
            h.step(Op::CommitJsTurn, false);
            h.step(Op::BeStepCmd, false); // Preload applied (opened=true)

            h.step(Op::JsPlay, false); // w1
            h.step(Op::CommitJsTurn, false); // [Play_1] in cmd_queue
            h.step(Op::JsPause, false); // aborts w1
            h.step(Op::CommitJsTurn, false); // [Pause_1] in cmd_queue, pending_pauses=1
            assert_eq!(h.state.pending_pauses.get(), 1, "{kind:?}");

            h.step(Op::BeFail, false); // Preload fails before Play_1/Pause_1 dequeue
            h.step(Op::PollNonBuf, false); // delivers Failed while pending_pauses == 1
            assert_eq!(
                h.state.pending_pauses.get(),
                1,
                "{kind:?}: Failed must NOT release pending_pauses"
            );

            h.step(Op::JsPlay, false); // w2 held in state.queued
            h.step(Op::CommitJsTurn, false); // stays held behind pending_pauses == 1
            assert!(h.state.has_unsent_play(), "{kind:?}");

            // Backend dequeues Play_1, emits metadata Load, then dequeues Pause_1 (Paused_1).
            h.step(Op::BeStepCmd, false); // Play_1
            h.step(Op::BeLoad, false); // metadata Load before Playing
            h.step(Op::BeStepCmd, false); // Pause_1 -> emits Paused_1

            // Poll Load first, then Paused_1 -> flushes Play_2 cleanly.
            h.step(Op::PollNonBuf, false); // Load
            assert_eq!(h.state.pending_pauses.get(), 1, "{kind:?}");
            assert!(h.waits[1].borrow().0.is_none(), "{kind:?}");
            h.step(Op::CommitJsTurn, false); // polls Paused_1 -> pending_pauses 1->0 -> flushes Play_2
            assert_eq!(h.state.pending_pauses.get(), 0, "{kind:?}");
            assert!(
                h.waits[1].borrow().0.is_none(),
                "{kind:?}: Paused_1 must not spuriously abort w2"
            );

            h.drain();
            assert_sound("p0-2-trace-a", &[], &h);
            assert_eq!(h.state.state(), AudioPlayerState::Playing, "{kind:?}");
            assert_eq!(h.outcomes(), vec![Outcome::Abort, Outcome::Ok], "{kind:?}");
        }

        // 2. P0-2 Trace B: Same prefix, but Play_1 finishes preparing and emits
        //    [Load, Playing_1] BEFORE Pause_1 is dequeued. Stale Playing_1 must
        //    NOT prematurely resolve w2 because pending_pauses == 1 holds Play_2
        //    until Paused_1 arrives.
        for kind in [
            BackendKind::NativeAsync,
            BackendKind::AndroidOrHeadless,
            BackendKind::Web,
        ] {
            let mut h = Harness::new_async_cmds(kind);
            h.step(Op::JsPreload, false);
            h.step(Op::CommitJsTurn, false);
            h.step(Op::BeStepCmd, false);

            h.step(Op::JsPlay, false); // w1
            h.step(Op::CommitJsTurn, false); // [Play_1]
            h.step(Op::JsPause, false); // aborts w1
            h.step(Op::CommitJsTurn, false); // [Pause_1], pending_pauses=1

            h.step(Op::BeFail, false); // Preload fails
            h.step(Op::PollNonBuf, false); // Failed while pending_pauses == 1
            h.step(Op::JsPlay, false); // w2 held
            h.step(Op::CommitJsTurn, false); // still held

            // Backend dequeues Play_1 and completes Load + Playing_1 before Pause_1.
            h.step(Op::BeStepCmd, false); // Play_1
            h.step(Op::BeLoad, false);
            h.step(Op::BePlay, false); // Playing_1

            // Poll Load and Playing_1: w2 MUST NOT resolve prematurely!
            h.step(Op::PollNonBuf, false); // Load
            h.step(Op::PollNonBuf, false); // Playing_1 (ignored because pending_pauses == 1)
            assert_eq!(h.state.pending_pauses.get(), 1, "{kind:?}");
            assert!(
                h.waits[1].borrow().0.is_none(),
                "{kind:?}: stale Playing_1 must not prematurely resolve w2"
            );
            assert_eq!(h.state.state(), AudioPlayerState::Loading, "{kind:?}");

            // Now Pause_1 dequeues -> Paused_1 releases pending_pauses -> Play_2 flushes & resolves Ok.
            h.step(Op::BeStepCmd, false); // Pause_1 -> Paused_1
            h.step(Op::CommitJsTurn, false); // flushes Play_2
            assert!(h.waits[1].borrow().0.is_none(), "{kind:?}");
            h.drain();
            assert_sound("p0-2-trace-b", &[], &h);
            assert_eq!(h.state.state(), AudioPlayerState::Playing, "{kind:?}");
            assert_eq!(h.outcomes(), vec![Outcome::Abort, Outcome::Ok], "{kind:?}");
        }

        // 3. Single-pause local coalescing: Play_2 -> Pause_2 -> Play_3 while
        //    Pause_1 is still unacknowledged dispatches only Play_3 after Paused_1.
        {
            let state = State::default();
            let (waker, wakes) = count_waker();
            *state.task_waker.borrow_mut() = Some(waker);

            let mut dispatched = Vec::new();
            let w1: PlayWait = Rc::default();
            assert!(state.begin_play_with(w1.clone(), || {}));
            state.flush_queued_with(false, || Poll::Pending, |cmd| dispatched.push(cmd));
            assert!(state.pause_turn_with(|| {}));
            state.flush_queued_with(false, || Poll::Pending, |cmd| dispatched.push(cmd));
            assert_eq!(dispatched, vec![Queued::Play, Queued::Pause]);
            assert_eq!(state.pending_pauses.get(), 1);
            dispatched.clear();

            let w2: PlayWait = Rc::default();
            assert!(state.begin_play_with(w2.clone(), || {}));
            state.flush_queued_with(false, || Poll::Pending, |cmd| dispatched.push(cmd));
            assert!(dispatched.is_empty());

            assert!(state.pause_turn_with(|| {}));
            state.flush_queued_with(false, || Poll::Pending, |cmd| dispatched.push(cmd));
            assert!(dispatched.is_empty());
            assert_eq!(state.pending_pauses.get(), 1);

            let w3: PlayWait = Rc::default();
            assert!(state.begin_play_with(w3.clone(), || {}));
            state.flush_queued_with(false, || Poll::Pending, |cmd| dispatched.push(cmd));
            assert!(dispatched.is_empty());

            // Stale Failed does NOT release pending_pauses; Paused_1 does.
            let mut inbox = VecDeque::from([
                AudioEvent::Failed {
                    error: AudioError::Network,
                    message: "stale".into(),
                },
                AudioEvent::Paused,
            ]);
            state.flush_queued_with(false, || poll_deque(&mut inbox), |cmd| dispatched.push(cmd));
            assert_eq!(state.pending_pauses.get(), 0);
            assert_eq!(wakes.load(Ordering::Relaxed), 1);
            assert_eq!(dispatched, vec![Queued::Play]);

            state.apply_event(AudioEvent::Load {
                duration: Some(Duration::from_secs(10)),
            });
            state.apply_event(AudioEvent::Playing);
            assert_eq!(state.state(), AudioPlayerState::Playing);
            assert!(is_abort_error(
                w1.borrow().0.as_ref().unwrap().as_ref().unwrap_err()
            ));
            assert!(is_abort_error(
                w2.borrow().0.as_ref().unwrap().as_ref().unwrap_err()
            ));
            assert!(matches!(w3.borrow().0, Some(Ok(()))));
        }
    }

    #[test]
    fn os_resume_from_all_four_settled_paused_paths_transitions_to_playing() {
        for kind in [
            BackendKind::NativeAsync,
            BackendKind::AndroidOrHeadless,
            BackendKind::Web,
        ] {
            // Path 1: after_app_pause
            {
                let mut h = Harness::new(kind);
                h.step(Op::JsPlay, true);
                h.step(Op::CommitJsTurn, true);
                h.step(Op::BePrepare, true);
                h.drain();
                assert_eq!(h.state.state(), AudioPlayerState::Playing, "{kind:?}");
                h.step(Op::JsPause, true);
                h.drain();
                assert_eq!(h.state.state(), AudioPlayerState::Paused, "{kind:?}");
                h.step(Op::BeOsResume, true);
                h.drain();
                assert_sound("os-resume-app-pause", &[], &h);
                assert_eq!(h.state.state(), AudioPlayerState::Playing, "{kind:?}");
            }

            // Path 2: after_preopen_play_pause (coalesced to Preload -> BeLoad -> BeOsResume)
            {
                let mut h = Harness::new(kind);
                h.step(Op::JsPlay, false);
                h.step(Op::JsPause, false);
                h.step(Op::CommitJsTurn, false);
                h.step(Op::BeLoad, false);
                h.drain();
                assert_eq!(h.state.state(), AudioPlayerState::Paused, "{kind:?}");
                h.step(Op::BeOsResume, false);
                h.drain();
                assert_sound("os-resume-preopen-pause", &[], &h);
                assert_eq!(h.state.state(), AudioPlayerState::Playing, "{kind:?}");
            }

            // Path 3: after_ended_raced_pause (BeEnd races before app JsPause -> Pause_1 acks -> BeOsResume)
            {
                let mut h = Harness::new_async_cmds(kind);
                h.step(Op::JsPlay, false);
                h.drain();
                assert_eq!(h.state.state(), AudioPlayerState::Playing, "{kind:?}");
                h.step(Op::BeEnd, false); // Ended sitting in inbox; unpaused stays true
                // App calls pause without syncing Ended first: simulate via pause_turn_with(|| {})
                assert!(h.state.pause_turn_with(|| {}));
                h.step(Op::CommitJsTurn, false); // polls Ended (kept Queued::Pause!) then flushes Pause -> pending_pauses=1
                assert_eq!(h.state.pending_pauses.get(), 1, "{kind:?}");
                h.drain();
                assert_eq!(h.state.state(), AudioPlayerState::Paused, "{kind:?}");
                h.step(Op::BeOsResume, false);
                h.drain();
                assert_sound("os-resume-ended-raced-pause", &[], &h);
                assert_eq!(h.state.state(), AudioPlayerState::Playing, "{kind:?}");
            }

            // Path 4: after_os_pause (phone call pauses, then OS resumes)
            {
                let mut h = Harness::new(kind);
                h.step(Op::JsPlay, true);
                h.drain();
                assert_eq!(h.state.state(), AudioPlayerState::Playing, "{kind:?}");
                h.step(Op::BeOsPause, true);
                h.drain();
                assert_eq!(h.state.state(), AudioPlayerState::Paused, "{kind:?}");
                h.step(Op::BeOsResume, true);
                h.drain();
                assert_sound("os-resume-os-pause", &[], &h);
                assert_eq!(h.state.state(), AudioPlayerState::Playing, "{kind:?}");
            }
        }
    }

    #[test]
    fn phone_call_os_pause_then_app_pause_dispatches_once_with_zero_pending_pauses_on_native() {
        for (always_acks_pause, expected_pending) in [(false, 0u32), (true, 1u32)] {
            let state = State::default();
            let w1: PlayWait = Rc::default();
            assert!(state.begin_play_with(w1.clone(), || {}));
            let mut dispatched = Vec::new();
            state.flush_queued_with(
                always_acks_pause,
                || Poll::Pending,
                |cmd| dispatched.push(cmd),
            );
            assert_eq!(dispatched, vec![Queued::Play]);
            dispatched.clear();

            state.apply_event(AudioEvent::Playing);
            assert_eq!(state.state(), AudioPlayerState::Playing);
            assert!(state.backend_unpaused.get());

            // Incoming phone call: unsolicited OS Paused.
            state.apply_event(AudioEvent::Paused);
            assert_eq!(state.state(), AudioPlayerState::Paused);
            assert!(!state.backend_unpaused.get());
            assert!(state.os_paused.get());

            // App calls pause(): dispatches Pause once so native backends clear held / abandon focus.
            assert!(state.pause_turn_with(|| {}));
            assert!(!state.os_paused.get());
            state.flush_queued_with(
                always_acks_pause,
                || Poll::Pending,
                |cmd| dispatched.push(cmd),
            );
            assert_eq!(dispatched, vec![Queued::Pause]);
            assert_eq!(state.pending_pauses.get(), expected_pending);
            dispatched.clear();

            if expected_pending == 1 {
                state.apply_event(AudioEvent::Paused);
                assert_eq!(state.pending_pauses.get(), 0);
            }

            // Second app pause() is an idempotent no-op.
            assert!(!state.pause_turn_with(|| {}));
            state.flush_queued_with(
                always_acks_pause,
                || Poll::Pending,
                |cmd| dispatched.push(cmd),
            );
            assert!(dispatched.is_empty());
            assert_eq!(state.pending_pauses.get(), 0);
        }
    }

    #[test]
    fn post_failed_same_turn_play_pause_neutralizes_zombie_play_and_stays_paused() {
        for kind in [
            BackendKind::NativeAsync,
            BackendKind::AndroidOrHeadless,
            BackendKind::Web,
        ] {
            let mut h = Harness::new_async_cmds(kind);
            h.step(Op::JsPreload, false);
            h.step(Op::CommitJsTurn, false);
            h.step(Op::BeStepCmd, false); // Preload applied (opened=true)

            // Play_1 flushed to async cmd_queue (not yet dequeued by backend).
            h.step(Op::JsPlay, false); // w1
            h.step(Op::CommitJsTurn, false); // [Play_1] sits in cmd_queue

            // Preload fails before Play_1 is dequeued.
            h.step(Op::BeFail, false);
            h.step(Op::PollNonBuf, false); // Failed while sent_play_active == true -> zombie_play_possible = true
            assert!(h.state.zombie_play_possible.get(), "{kind:?}");
            assert_eq!(h.state.state(), AudioPlayerState::Idle, "{kind:?}");

            // Same-turn JsPlay -> JsPause keeps zombie_play_possible == true!
            h.step(Op::JsPlay, false); // w2
            h.step(Op::JsPause, false); // aborts w2, coalesces Play->Preload
            assert!(h.state.zombie_play_possible.get(), "{kind:?}");
            assert_eq!(h.state.state(), AudioPlayerState::Paused, "{kind:?}");

            // Backend now dequeues the old zombie Play_1 and starts playing.
            h.step(Op::BeStepCmd, false); // pops zombie [Play_1]
            h.step(Op::BePrepare, false); // emits Load + zombie Playing!

            // Drain: State recognizes zombie Playing, dispatches corrective Pause,
            // and stays Paused!
            h.drain();
            assert_sound("zombie-play-neutralized", &[], &h);
            assert_eq!(h.state.state(), AudioPlayerState::Paused, "{kind:?}");
            assert!(!h.backend.playing, "{kind:?}");
            assert_eq!(
                h.outcomes(),
                vec![Outcome::Failed, Outcome::Abort],
                "{kind:?}"
            );
        }
    }

    #[test]
    fn zombie_playing_in_inbox_before_js_play_strips_pause_and_adopts_playback() {
        // 1. From Idle after Failed (zombie_play_possible == true): zombie
        //    Playing sits in inbox when JsPlay runs. `begin_play_with` strips
        //    the `Queued::Pause` pushed during `sync()` and adopts playback
        //    without dispatching Pause or Play.
        for kind in [
            BackendKind::NativeAsync,
            BackendKind::AndroidOrHeadless,
            BackendKind::Web,
        ] {
            let mut h = Harness::new_async_cmds(kind);
            h.step(Op::JsPreload, false);
            h.step(Op::CommitJsTurn, false);
            h.step(Op::BeStepCmd, false); // Preload applied

            h.step(Op::JsPlay, false); // w1
            h.step(Op::CommitJsTurn, false); // [Play_1] sits in cmd_queue

            h.step(Op::BeFail, false);
            h.step(Op::PollNonBuf, false); // Failed while sent_play_active == true
            assert_eq!(h.state.state(), AudioPlayerState::Idle, "{kind:?}");
            assert!(h.state.zombie_play_possible.get(), "{kind:?}");

            // Zombie Play_1 dequeues and starts playing (Playing sits in inbox).
            h.step(Op::BeStepCmd, false);
            h.step(Op::BePrepare, false);

            // JsPlay drains zombie Playing during sync(), strips Queued::Pause,
            // and adopts the live stream cleanly.
            h.step(Op::JsPlay, false); // w2
            assert_eq!(h.state.state(), AudioPlayerState::Playing, "{kind:?}");
            assert!(h.state.queued.borrow().is_empty(), "{kind:?}");
            assert!(matches!(h.waits[1].borrow().0, Some(Ok(()))), "{kind:?}");

            h.drain();
            assert_sound("zombie-playing-from-idle", &[], &h);
            assert_eq!(h.state.state(), AudioPlayerState::Playing, "{kind:?}");
            assert_eq!(h.outcomes(), vec![Outcome::Failed, Outcome::Ok], "{kind:?}");
        }

        // 2. From Paused after Failed + same-turn play() -> pause()
        //    (zombie_play_possible == true, queued == [Preload]): zombie
        //    Playing sits in inbox when JsPlay runs. `begin_play_with` strips
        //    both Preload and the Pause pushed during sync(), adopting playback.
        for kind in [
            BackendKind::NativeAsync,
            BackendKind::AndroidOrHeadless,
            BackendKind::Web,
        ] {
            let mut h = Harness::new_async_cmds(kind);
            h.step(Op::JsPreload, false);
            h.step(Op::CommitJsTurn, false);
            h.step(Op::BeStepCmd, false);

            h.step(Op::JsPlay, false); // w1
            h.step(Op::CommitJsTurn, false); // [Play_1] in cmd_queue

            h.step(Op::BeFail, false);
            h.step(Op::PollNonBuf, false);
            assert!(h.state.zombie_play_possible.get(), "{kind:?}");

            h.step(Op::JsPlay, false); // w2
            h.step(Op::JsPause, false); // aborts w2, queued = [Preload], zombie_play_possible stays true
            assert_eq!(h.state.state(), AudioPlayerState::Paused, "{kind:?}");
            assert!(h.state.zombie_play_possible.get(), "{kind:?}");

            h.step(Op::BeStepCmd, false); // pops zombie [Play_1]
            h.step(Op::BePrepare, false); // zombie Playing sits in inbox

            h.step(Op::JsPlay, false); // w3
            assert_eq!(h.state.state(), AudioPlayerState::Playing, "{kind:?}");
            assert!(h.state.queued.borrow().is_empty(), "{kind:?}");
            assert!(matches!(h.waits[2].borrow().0, Some(Ok(()))), "{kind:?}");

            h.drain();
            assert_sound("zombie-playing-from-paused", &[], &h);
            assert_eq!(h.state.state(), AudioPlayerState::Playing, "{kind:?}");
            assert_eq!(
                h.outcomes(),
                vec![Outcome::Failed, Outcome::Abort, Outcome::Ok],
                "{kind:?}"
            );
        }
    }

    #[test]
    fn tight_loop_seek_play_pause_bounds_queued_len_to_three() {
        let mut h = Harness::new(BackendKind::NativeAsync);
        for _ in 0..32 {
            h.step(Op::JsSeek, false);
            h.step(Op::JsPlay, false);
            h.step(Op::JsPause, false);
            assert!(h.state.queued.borrow().len() <= 3);
        }
        h.drain();
        assert_sound("tight-loop-seek", &[], &h);
        assert_eq!(h.state.state(), AudioPlayerState::Paused);
    }

    #[test]
    fn play_while_already_playing_resolves_and_does_not_block_ended() {
        // 1. Android / FakeAudio emits no duplicate Playing when already playing.
        let mut h = Harness::new(BackendKind::AndroidOrHeadless);
        h.step(Op::JsPlay, true);
        h.step(Op::CommitJsTurn, true);
        h.step(Op::BePrepare, true);
        h.drain();
        assert_eq!(h.state.state(), AudioPlayerState::Playing);

        h.step(Op::JsPlay, true);
        assert!(
            h.state.queued.borrow().is_empty(),
            "must not queue redundant Play"
        );
        assert!(matches!(h.waits[1].borrow().0, Some(Ok(()))));
        assert!(h.state.plays.borrow().is_empty());

        h.step(Op::BeEnd, true);
        h.drain();
        assert_eq!(h.state.state(), AudioPlayerState::Ended);
        assert_eq!(h.outcomes(), vec![Outcome::Ok, Outcome::Ok]);

        // 2. Rebuffering while playing: play() waits without queueing Play,
        //    and settles Ok on Buffer { buffering: false }.
        let mut h2 = Harness::new(BackendKind::AndroidOrHeadless);
        h2.step(Op::JsPlay, true);
        h2.step(Op::CommitJsTurn, true);
        h2.step(Op::BePrepare, true);
        h2.drain();
        h2.step(Op::BeBufStart, true);
        h2.step(Op::PollEvent, true);
        assert_eq!(h2.state.state(), AudioPlayerState::Loading);

        h2.step(Op::JsPlay, true);
        assert!(
            h2.state.queued.borrow().is_empty(),
            "must not queue Play while rebuffering"
        );
        assert!(h2.waits[1].borrow().0.is_none());

        h2.step(Op::BeBufEnd, true);
        h2.step(Op::PollEvent, true);
        assert_eq!(h2.state.state(), AudioPlayerState::Playing);
        assert!(matches!(h2.waits[1].borrow().0, Some(Ok(()))));

        // 3. Rebuffering while playing followed directly by Ended: settles
        //    the waiting play() Ok without leaking plays.
        let mut h3 = Harness::new(BackendKind::Web);
        h3.step(Op::JsPlay, true);
        h3.step(Op::CommitJsTurn, true);
        h3.step(Op::BePrepare, true);
        h3.drain();
        h3.step(Op::BeBufStart, true);
        h3.step(Op::PollEvent, true);
        assert_eq!(h3.state.state(), AudioPlayerState::Loading);
        h3.step(Op::JsPlay, true);
        assert!(h3.waits[1].borrow().0.is_none());
        h3.step(Op::BeEnd, true);
        h3.drain();
        assert_eq!(h3.state.state(), AudioPlayerState::Ended);
        assert!(h3.state.plays.borrow().is_empty());
        assert_eq!(h3.outcomes(), vec![Outcome::Ok, Outcome::Ok]);
    }

    #[test]
    fn unsolicited_pause_queued_before_js_pause_and_play_converges_across_native_and_web() {
        let trace = [
            Op::JsPlay,
            Op::CommitJsTurn,
            Op::BePrepare,
            Op::PollNonBuf,
            Op::PollNonBuf,
            Op::BeOsPause,
            Op::JsPause,
            Op::JsPlay,
            Op::CommitJsTurn,
        ];
        let mut native = Harness::new(BackendKind::NativeAsync);
        let mut android = Harness::new(BackendKind::AndroidOrHeadless);
        let mut web = Harness::new(BackendKind::Web);
        for &op in &trace {
            native.step(op, true);
            android.step(op, true);
            web.step(op, true);
        }
        native.drain();
        android.drain();
        web.drain();
        assert_pair_converged("native vs android", &trace, &native, &android);
        assert_pair_converged("android vs web", &trace, &android, &web);
        assert_eq!(web.state.state(), AudioPlayerState::Playing);
        assert_eq!(web.outcomes(), vec![Outcome::Ok, Outcome::Ok]);
    }

    #[test]
    fn world_1_and_world_2_uncommitted_fail_races_converge_without_leaks() {
        // World 1: [JsPlay, CommitJsTurn, JsPause, CommitJsTurn, PollNonBuf,
        //           JsPlay, JsPause, JsPlay, BeFail, CommitJsTurn] -> Playing,
        //          [Abort, Abort, Ok] on all 3 backends.
        let world1 = [
            Op::JsPlay,
            Op::CommitJsTurn,
            Op::JsPause,
            Op::CommitJsTurn,
            Op::PollNonBuf,
            Op::JsPlay,
            Op::JsPause,
            Op::JsPlay,
            Op::BeFail,
            Op::CommitJsTurn,
        ];
        for kind in [
            BackendKind::NativeAsync,
            BackendKind::AndroidOrHeadless,
            BackendKind::Web,
        ] {
            let mut h = Harness::new(kind);
            for &op in &world1 {
                h.step(op, false);
            }
            h.drain();
            assert_sound("world1", &world1, &h);
            assert_eq!(h.state.state(), AudioPlayerState::Playing, "{kind:?}");
            assert_eq!(
                h.outcomes(),
                vec![Outcome::Abort, Outcome::Abort, Outcome::Ok],
                "{kind:?}"
            );
        }

        // World 2: [JsPlay, CommitJsTurn, JsPause, JsPlay, BeFail,
        //           CommitJsTurn, BeOsPause] -> Idle ([Abort, Failed]), zero
        //          leaked plays on all 3 backends.
        let world2 = [
            Op::JsPlay,
            Op::CommitJsTurn,
            Op::JsPause,
            Op::JsPlay,
            Op::BeFail,
            Op::CommitJsTurn,
            Op::BeOsPause,
        ];
        for kind in [
            BackendKind::NativeAsync,
            BackendKind::AndroidOrHeadless,
            BackendKind::Web,
        ] {
            let mut h = Harness::new(kind);
            for &op in &world2 {
                h.step(op, false);
            }
            h.drain();
            assert_sound("world2", &world2, &h);
            assert_eq!(h.state.state(), AudioPlayerState::Idle, "{kind:?}");
            assert_eq!(
                h.outcomes(),
                vec![Outcome::Abort, Outcome::Failed],
                "{kind:?}"
            );
        }
    }

    #[test]
    fn exhaustive_3_backend_length_0_to_5_converges() {
        const OPS: [Op; 9] = [
            Op::JsPlay,
            Op::JsPause,
            Op::JsPreload,
            Op::CommitJsTurn,
            Op::PollNonBuf,
            Op::BePrepare,
            Op::BeEnd,
            Op::BeFail,
            Op::BeOsPause,
        ];
        let mut checked = 0usize;
        for len in 0..=5 {
            let total = OPS.len().pow(len as u32);
            for mut code in 0..total {
                let mut trace = Vec::with_capacity(len);
                for _ in 0..len {
                    trace.push(OPS[code % OPS.len()]);
                    code /= OPS.len();
                }
                let mut native = Harness::new(BackendKind::NativeAsync);
                let mut android = Harness::new(BackendKind::AndroidOrHeadless);
                let mut web = Harness::new(BackendKind::Web);
                for &op in &trace {
                    native.step(op, true);
                    android.step(op, true);
                    web.step(op, true);
                }
                native.drain();
                android.drain();
                web.drain();
                assert_pair_converged("exhaustive native vs android", &trace, &native, &android);
                assert_pair_converged("exhaustive android vs web", &trace, &android, &web);
                checked += 1;
            }
        }
        assert_eq!(checked, 66_430);
    }

    #[test]
    fn prng_2000_3_backend_30_step_15_op_converges() {
        const OPS: [Op; 15] = [
            Op::JsPlay,
            Op::JsPause,
            Op::JsPreload,
            Op::JsSeek,
            Op::CommitJsTurn,
            Op::PollNonBuf,
            Op::BeLoad,
            Op::BePlay,
            Op::BeEnd,
            Op::BeFail,
            Op::BeFailClose,
            Op::BeOsPause,
            Op::BeOsResume,
            Op::BeBufStart,
            Op::BeBufEnd,
        ];
        let mut seed: u64 = 0x5EED_A0D1_3B3E_2026;
        let mut next_u64 = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };

        for _ in 0..2_000 {
            let mut trace = Vec::with_capacity(30);
            for _ in 0..30 {
                trace.push(OPS[(next_u64() as usize) % OPS.len()]);
            }
            let mut native = Harness::new(BackendKind::NativeAsync);
            let mut android = Harness::new(BackendKind::AndroidOrHeadless);
            let mut web = Harness::new(BackendKind::Web);
            for &op in &trace {
                native.step(op, true);
                android.step(op, true);
                web.step(op, true);
            }
            native.drain();
            android.drain();
            web.drain();
            assert_pair_converged("prng-3b native vs android", &trace, &native, &android);
            assert_pair_converged("prng-3b android vs web", &trace, &android, &web);
        }
    }

    #[test]
    fn prng_2000_cross_thread_native_android_uncommitted_interleavings() {
        const OPS: [Op; 15] = [
            Op::JsPlay,
            Op::JsPause,
            Op::JsPreload,
            Op::JsSeek,
            Op::CommitJsTurn,
            Op::PollNonBuf,
            Op::BeLoad,
            Op::BePlay,
            Op::BeEnd,
            Op::BeFail,
            Op::BeFailClose,
            Op::BeOsPause,
            Op::BeOsResume,
            Op::BeBufStart,
            Op::BeBufEnd,
        ];
        let mut seed: u64 = 0xC055_74E4_AD10_2026;
        let mut next_u64 = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };

        for _ in 0..2_000 {
            let mut trace = Vec::with_capacity(30);
            for _ in 0..30 {
                trace.push(OPS[(next_u64() as usize) % OPS.len()]);
            }
            let mut native = Harness::new(BackendKind::NativeAsync);
            let mut android = Harness::new(BackendKind::AndroidOrHeadless);
            for &op in &trace {
                native.step(op, false);
                android.step(op, false);
            }
            native.drain();
            android.drain();
            assert_pair_converged("cross-thread native vs android", &trace, &native, &android);
        }
    }

    #[test]
    fn prng_2000_async_cmd_queue_16_op_native_android_converges() {
        const OPS: [Op; 16] = [
            Op::JsPlay,
            Op::JsPause,
            Op::JsPreload,
            Op::JsSeek,
            Op::CommitJsTurn,
            Op::PollNonBuf,
            Op::BeLoad,
            Op::BePlay,
            Op::BeEnd,
            Op::BeFail,
            Op::BeFailClose,
            Op::BeOsPause,
            Op::BeOsResume,
            Op::BeBufStart,
            Op::BeBufEnd,
            Op::BeStepCmd,
        ];
        let mut seed: u64 = 0xA51C_C3D0_9E0E_2026;
        let mut next_u64 = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };

        for _ in 0..2_000 {
            let mut trace = Vec::with_capacity(30);
            for _ in 0..30 {
                trace.push(OPS[(next_u64() as usize) % OPS.len()]);
            }
            let mut native = Harness::new_async_cmds(BackendKind::NativeAsync);
            let mut android = Harness::new_async_cmds(BackendKind::AndroidOrHeadless);
            for &op in &trace {
                native.step(op, false);
                android.step(op, false);
            }
            native.drain();
            android.drain();
            assert_pair_converged("async-cmd-16 native vs android", &trace, &native, &android);
        }
    }

    #[test]
    fn prng_2000_async_cmd_queue_16_op_raw_poll_all_backends_sound() {
        const OPS: [Op; 16] = [
            Op::JsPlay,
            Op::JsPause,
            Op::JsPreload,
            Op::JsSeek,
            Op::CommitJsTurn,
            Op::PollEvent,
            Op::BeLoad,
            Op::BePlay,
            Op::BeEnd,
            Op::BeFail,
            Op::BeFailClose,
            Op::BeOsPause,
            Op::BeOsResume,
            Op::BeBufStart,
            Op::BeBufEnd,
            Op::BeStepCmd,
        ];
        let mut seed: u64 = 0x7A0B_F011_50AD_2026;
        let mut next_u64 = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };

        for _ in 0..2_000 {
            let mut trace = Vec::with_capacity(30);
            for _ in 0..30 {
                trace.push(OPS[(next_u64() as usize) % OPS.len()]);
            }
            for kind in [
                BackendKind::NativeAsync,
                BackendKind::AndroidOrHeadless,
                BackendKind::Web,
            ] {
                let mut h = Harness::new_async_cmds(kind);
                for &op in &trace {
                    h.step(op, false);
                }
                h.drain();
                assert_sound("async-cmd-16-raw", &trace, &h);
            }
        }
    }

    #[test]
    fn synchronous_pause_ack_or_close_inside_dispatch_does_not_deadlock() {
        // 1. Synchronous `AudioEvent::Paused` delivered inside `dispatch(Queued::Pause)`
        //    must consume the committed `pending_pauses == 1` ack without setting
        //    `os_paused` or deadlocking subsequent `play()` calls.
        for always_acks_pause in [false, true] {
            let state = State::default();
            let w1: PlayWait = Rc::default();
            assert!(state.begin_play_with(w1.clone(), || {}));
            let mut initial = Vec::new();
            state.flush_queued_with(always_acks_pause, || Poll::Pending, |cmd| initial.push(cmd));
            assert_eq!(initial, vec![Queued::Play]);
            assert!(state.backend_unpaused.get());

            assert!(state.pause_turn_with(|| {}));
            assert!(is_abort_error(
                w1.borrow().0.as_ref().unwrap().as_ref().unwrap_err()
            ));

            let mut saw_pause = false;
            state.flush_queued_with(
                always_acks_pause,
                || Poll::Pending,
                |cmd| {
                    if cmd == Queued::Pause {
                        saw_pause = true;
                        assert_eq!(
                            state.pending_pauses.get(),
                            1,
                            "pending_pauses must be committed before dispatch(Queued::Pause)"
                        );
                        state.apply_event(AudioEvent::Paused);
                    }
                },
            );
            assert!(saw_pause);
            assert_eq!(state.pending_pauses.get(), 0);
            assert!(!state.os_paused.get());
            assert_eq!(state.state(), AudioPlayerState::Paused);
            assert!(state.queued.borrow().is_empty());

            // Subsequent `play()` flushes immediately and resolves cleanly.
            let w2: PlayWait = Rc::default();
            assert!(state.begin_play_with(w2.clone(), || {}));
            let mut resumed = Vec::new();
            state.flush_queued_with(always_acks_pause, || Poll::Pending, |cmd| resumed.push(cmd));
            assert_eq!(resumed, vec![Queued::Play]);
            state.apply_event(AudioEvent::Playing);
            assert_eq!(state.state(), AudioPlayerState::Playing);
            assert!(matches!(w2.borrow().0, Some(Ok(()))));
        }

        // 2. Synchronous `close()` inside `dispatch(Queued::Pause)` must leave
        //    `pending_pauses == 0`, `!os_paused`, and skip trailing commands in
        //    the same flushed batch.
        {
            let state = State::default();
            let w1: PlayWait = Rc::default();
            assert!(state.begin_play_with(w1.clone(), || {}));
            state.flush_queued_with(false, || Poll::Pending, |_| {});
            assert!(state.pause_turn_with(|| {}));
            state
                .queued
                .borrow_mut()
                .push(Queued::Seek(Duration::from_secs(2)));

            let mut dispatched = Vec::new();
            state.flush_queued_with(
                false,
                || Poll::Pending,
                |cmd| {
                    dispatched.push(cmd);
                    if cmd == Queued::Pause {
                        assert_eq!(state.pending_pauses.get(), 1);
                        state.close();
                    }
                },
            );
            assert_eq!(dispatched, vec![Queued::Pause]);
            assert!(state.closed.get());
            assert_eq!(state.pending_pauses.get(), 0);
            assert!(!state.os_paused.get());
            assert!(state.queued.borrow().is_empty());
        }

        // 3. Synchronous `finish_stream_eof()` inside `dispatch(Queued::Pause)`
        //    must leave `pending_pauses == 0`, `!os_paused`, take and wake
        //    `task_waker`, and skip trailing commands in the same flushed batch.
        {
            let state = State::default();
            let w1: PlayWait = Rc::default();
            assert!(state.begin_play_with(w1.clone(), || {}));
            state.flush_queued_with(false, || Poll::Pending, |_| {});
            assert!(state.pause_turn_with(|| {}));
            state
                .queued
                .borrow_mut()
                .push(Queued::Seek(Duration::from_secs(2)));

            let (waker, wakes) = count_waker();
            *state.task_waker.borrow_mut() = Some(waker);

            let mut dispatched = Vec::new();
            state.flush_queued_with(
                false,
                || Poll::Pending,
                |cmd| {
                    dispatched.push(cmd);
                    if cmd == Queued::Pause {
                        assert_eq!(state.pending_pauses.get(), 1);
                        state.finish_stream_eof();
                    }
                },
            );
            assert_eq!(dispatched, vec![Queued::Pause]);
            assert!(state.stream_ended.get());
            assert_eq!(state.pending_pauses.get(), 0);
            assert!(!state.os_paused.get());
            assert!(state.queued.borrow().is_empty());
            assert!(state.task_waker.borrow().is_none());
            assert_eq!(wakes.load(Ordering::Relaxed), 1);
        }
    }

    #[test]
    fn uncommitted_queued_pause_survives_unsolicited_os_pause_before_flush() {
        // 1. Playing -> pause_turn_with (unflushed Queued::Pause) -> unsolicited OS Paused
        //    -> flush_queued_with: must still dispatch Queued::Pause once so native/Android
        //    backends clear `held` / abandon audio focus (pending_pauses == 0 on native,
        //    1 -> 0 on Web), keep os_paused == false, and make a second pause a no-op.
        for always_acks_pause in [false, true] {
            let state = State::default();
            let w1: PlayWait = Rc::default();
            assert!(state.begin_play_with(w1.clone(), || {}));
            let mut initial = Vec::new();
            state.flush_queued_with(always_acks_pause, || Poll::Pending, |cmd| initial.push(cmd));
            assert_eq!(initial, vec![Queued::Play]);
            state.apply_event(AudioEvent::Playing);
            assert_eq!(state.state(), AudioPlayerState::Playing);
            assert!(matches!(w1.borrow().0, Some(Ok(()))));

            // App calls pause(), queuing Queued::Pause before flush runs.
            assert!(state.pause_turn_with(|| {}));
            assert_eq!(state.state(), AudioPlayerState::Paused);
            assert_eq!(*state.queued.borrow(), vec![Queued::Pause]);

            // Unsolicited OS Paused (e.g. phone call / transient focus loss) arrives
            // before flush_queued runs.
            state.apply_event(AudioEvent::Paused);
            assert!(!state.backend_unpaused.get());
            assert!(!state.os_paused.get());
            assert_eq!(state.state(), AudioPlayerState::Paused);
            assert_eq!(*state.queued.borrow(), vec![Queued::Pause]);

            // Flush dispatches the retained Queued::Pause once.
            let mut dispatched = Vec::new();
            state.flush_queued_with(
                always_acks_pause,
                || Poll::Pending,
                |cmd| {
                    dispatched.push(cmd);
                },
            );
            assert_eq!(dispatched, vec![Queued::Pause]);
            assert!(!state.os_paused.get());
            if always_acks_pause {
                assert_eq!(state.pending_pauses.get(), 1);
                state.apply_event(AudioEvent::Paused);
                assert_eq!(state.pending_pauses.get(), 0);
            } else {
                assert_eq!(state.pending_pauses.get(), 0);
            }
            assert!(!state.os_paused.get());
            assert_eq!(state.state(), AudioPlayerState::Paused);

            // Subsequent app pause is a no-op (does not re-dispatch Pause).
            assert!(!state.pause_turn_with(|| {}));
            assert!(state.queued.borrow().is_empty());
        }

        // 2. Idle (after Failed with zombie_play_possible) -> zombie Playing (queues Pause,
        //    stays Idle) -> unsolicited OS Paused -> flush_queued_with: state must remain
        //    Idle (not overwritten to Paused), os_paused stays false, and Queued::Pause
        //    still dispatches once.
        for always_acks_pause in [false, true] {
            let state = State::default();
            let w1: PlayWait = Rc::default();
            assert!(state.begin_play_with(w1.clone(), || {}));
            state.flush_queued_with(always_acks_pause, || Poll::Pending, |_| {});
            state.apply_event(AudioEvent::Failed {
                error: AudioError::Decode,
                message: "bad stream".into(),
            });
            assert_eq!(state.state(), AudioPlayerState::Idle);
            assert!(state.zombie_play_possible.get());

            // Zombie Playing arrives while Idle -> queues Queued::Pause and stays Idle.
            state.apply_event(AudioEvent::Playing);
            assert_eq!(state.state(), AudioPlayerState::Idle);
            assert_eq!(*state.queued.borrow(), vec![Queued::Pause]);

            // Unsolicited OS Paused arrives before flush -> state stays Idle, Pause retained.
            state.apply_event(AudioEvent::Paused);
            assert_eq!(state.state(), AudioPlayerState::Idle);
            assert!(!state.os_paused.get());
            assert_eq!(*state.queued.borrow(), vec![Queued::Pause]);

            // Flush dispatches Queued::Pause once.
            let mut dispatched = Vec::new();
            state.flush_queued_with(
                always_acks_pause,
                || Poll::Pending,
                |cmd| {
                    dispatched.push(cmd);
                },
            );
            assert_eq!(dispatched, vec![Queued::Pause]);
            assert_eq!(state.state(), AudioPlayerState::Idle);
            assert!(!state.os_paused.get());
            if always_acks_pause {
                assert_eq!(state.pending_pauses.get(), 1);
                state.apply_event(AudioEvent::Paused);
                assert_eq!(state.pending_pauses.get(), 0);
            } else {
                assert_eq!(state.pending_pauses.get(), 0);
            }
        }
    }

    #[test]
    fn failure_during_pending_pause_surfaces_error_and_idles_on_paused_ack() {
        // (a) Play -> flush -> Pause -> flush (pending_pauses == 1) -> Failed(Network) -> Paused
        //     with no queued retry Play: w1 rejects with AbortError, Paused ack drains the
        //     barrier, transitions state to Idle, and posts the network error once.
        for always_acks_pause in [false, true] {
            let state = State::default();
            let w1: PlayWait = Rc::default();
            assert!(state.begin_play_with(w1.clone(), || {}));
            let mut initial = Vec::new();
            state.flush_queued_with(always_acks_pause, || Poll::Pending, |cmd| initial.push(cmd));
            assert_eq!(initial, vec![Queued::Play]);
            assert!(state.dispatched_load.get());

            assert!(state.pause_turn_with(|| {}));
            assert!(is_abort_error(
                w1.borrow().0.as_ref().unwrap().as_ref().unwrap_err()
            ));
            assert_eq!(state.state(), AudioPlayerState::Paused);

            let mut paused = Vec::new();
            state.flush_queued_with(always_acks_pause, || Poll::Pending, |cmd| paused.push(cmd));
            assert_eq!(paused, vec![Queued::Pause]);
            assert_eq!(state.pending_pauses.get(), 1);

            state.apply_event(AudioEvent::Failed {
                error: AudioError::Network,
                message: "connection reset".into(),
            });
            assert_eq!(state.pending_pauses.get(), 1);
            assert!(!state.error_surfaced.get());
            assert_eq!(state.state(), AudioPlayerState::Paused);
            assert!(state.posted_errors.borrow().is_empty());

            state.apply_event(AudioEvent::Paused);
            assert_eq!(state.pending_pauses.get(), 0);
            assert!(!state.os_paused.get());
            assert!(state.error_surfaced.get());
            assert_eq!(state.state(), AudioPlayerState::Idle);
            assert_eq!(*state.posted_errors.borrow(), vec!["network"]);

            // Subsequent EOF does not re-post the already surfaced error.
            state.finish_stream_eof();
            assert_eq!(*state.posted_errors.borrow(), vec!["network"]);
        }

        // (b) Same sequence with a queued retry Play_2 (unsent_play && dispatched_load):
        //     Paused ack must not prematurely surface Play_1's stale failure or reject w2,
        //     so Play_2 flushes and resolves cleanly.
        for always_acks_pause in [false, true] {
            let state = State::default();
            let w1: PlayWait = Rc::default();
            assert!(state.begin_play_with(w1.clone(), || {}));
            state.flush_queued_with(always_acks_pause, || Poll::Pending, |_| {});
            assert!(state.dispatched_load.get());

            assert!(state.pause_turn_with(|| {}));
            assert!(is_abort_error(
                w1.borrow().0.as_ref().unwrap().as_ref().unwrap_err()
            ));
            state.flush_queued_with(always_acks_pause, || Poll::Pending, |_| {});
            assert_eq!(state.pending_pauses.get(), 1);

            state.apply_event(AudioEvent::Failed {
                error: AudioError::Network,
                message: "connection reset".into(),
            });
            assert!(!state.error_surfaced.get());
            assert!(state.posted_errors.borrow().is_empty());

            let w2: PlayWait = Rc::default();
            assert!(state.begin_play_with(w2.clone(), || {}));
            assert_eq!(state.state(), AudioPlayerState::Loading);
            assert_eq!(*state.queued.borrow(), vec![Queued::Play]);
            assert!(w2.borrow().0.is_none());

            state.apply_event(AudioEvent::Paused);
            assert_eq!(state.pending_pauses.get(), 0);
            assert!(!state.error_surfaced.get());
            assert_eq!(state.state(), AudioPlayerState::Loading);
            assert!(w2.borrow().0.is_none());
            assert!(state.posted_errors.borrow().is_empty());

            let mut retried = Vec::new();
            state.flush_queued_with(always_acks_pause, || Poll::Pending, |cmd| retried.push(cmd));
            assert_eq!(retried, vec![Queued::Play]);
            assert!(state.last_error.borrow().is_none());

            state.apply_event(AudioEvent::Playing);
            assert_eq!(state.state(), AudioPlayerState::Playing);
            assert!(matches!(w2.borrow().0, Some(Ok(()))));
            assert!(state.posted_errors.borrow().is_empty());
        }
    }

    #[test]
    fn queued_pause_deferred_failure_converges_across_native_android_and_web() {
        let traces: [(&str, [Op; 6]); 2] = [
            (
                "os-pause-before-js-pause",
                [
                    Op::JsPlay,
                    Op::CommitJsTurn,
                    Op::BeOsPause,
                    Op::JsPause,
                    Op::BeFail,
                    Op::CommitJsTurn,
                ],
            ),
            (
                "os-pause-after-js-pause",
                [
                    Op::JsPlay,
                    Op::CommitJsTurn,
                    Op::JsPause,
                    Op::BeOsPause,
                    Op::BeFail,
                    Op::CommitJsTurn,
                ],
            ),
        ];
        for (label, trace) in traces {
            let mut native = Harness::new(BackendKind::NativeAsync);
            let mut android = Harness::new(BackendKind::AndroidOrHeadless);
            let mut web = Harness::new(BackendKind::Web);
            for &op in &trace {
                native.step(op, false);
                android.step(op, false);
                web.step(op, false);
            }
            native.drain();
            android.drain();
            web.drain();
            assert_pair_converged(label, &trace, &native, &android);
            assert_pair_converged(label, &trace, &android, &web);
            for (name, h) in [("native", &native), ("android", &android), ("web", &web)] {
                assert_eq!(h.state.state(), AudioPlayerState::Idle, "{label} ({name})");
                assert!(h.state.error_surfaced.get(), "{label} ({name})");
                assert_eq!(
                    *h.state.posted_errors.borrow(),
                    vec!["network"],
                    "{label} ({name})"
                );
                assert_eq!(h.outcomes(), vec![Outcome::Abort], "{label} ({name})");
            }
        }
    }
}
