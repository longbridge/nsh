//! Sound for Rust components and the runtime's `Sound` / `AudioPlayer`
//! ([`crate::audio`]): loading a sound (its bytes through the image
//! loader, one decode per source per engine, the engine's limits), its
//! plays, and players.
//!
//! The limits are kept here, on the engine thread, so what JS asks never
//! raises them: [`MAX_SOUND_BYTES`](crate::audio::MAX_SOUND_BYTES) before the
//! platform sees the bytes, [`MAX_SOUNDS`](crate::audio::MAX_SOUNDS) before a
//! load starts, and the decoded length and size the platform reports.

#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Arc, Mutex};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
    task::{Poll, Waker},
    time::Duration,
};

use super::{Action, AudioAction, Executor, Task, ambient::executor};
#[cfg(not(target_arch = "wasm32"))]
use crate::image::loader::{self, Location, Priority};
use crate::{
    audio::{
        AudioCommand, AudioError, AudioEvent, AudioEvents, MAX_DECODED_BYTES, MAX_SOUND_BYTES,
        MAX_SOUND_DURATION, MAX_SOUNDS, PLAY_LATENCY, PlayerSettings,
    },
    image::ImageData,
    time::Instant,
};

/// Why a sound did not load, or a player failed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AudioFailure {
    /// What kind of failure.
    pub error: AudioError,
    /// What happened, in words.
    pub message: String,
    /// For [`AudioError::NotAllowed`]: the capability that would grant it
    /// (`audio`, `network`, `fs`), when the core refused it here.
    pub(crate) permission: Option<&'static str>,
}

impl Default for AudioFailure {
    fn default() -> Self {
        Self::new(AudioError::Failed, "")
    }
}

impl AudioFailure {
    fn new(error: AudioError, message: impl Into<String>) -> Self {
        Self {
            error,
            message: message.into(),
            permission: None,
        }
    }

    /// A refusal for want of `capability` (made where the core reads a
    /// sound itself, off the web).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) fn refused(capability: &'static str, message: impl Into<String>) -> Self {
        Self {
            permission: Some(capability),
            ..Self::new(AudioError::NotAllowed, message)
        }
    }
}

impl std::fmt::Display for AudioFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.error.as_str())
    }
}

/// An engine's sounds: one decoded buffer per source, and what they hold.
#[derive(Default)]
pub(crate) struct Sounds {
    /// By source key.
    sources: HashMap<String, Source>,
    /// The decoded audio on the platform: of the sources loaded and of the
    /// ones that play to their end.
    decoded: u64,
}

enum Source {
    Loading(Rc<Pending>),
    /// Held by the [`Sound`]s over it.
    Loaded(Weak<Buffer>),
    /// No [`Sound`] is left, and its last play goes on to its end.
    Ending(Ending),
}

/// A sound let go while it plays: still on the platform until its last play
/// ended, a load needs its room ([`Sounds::make_room`]), or it is loaded
/// again.
struct Ending {
    decoded: Decoded,
    ends: Instant,
    /// Unloads it at `ends`; cancelled when dropped.
    _timer: Task<()>,
}

impl Sounds {
    /// Sources loaded or loading, which [`MAX_SOUNDS`] bounds with the ones
    /// `ending`.
    fn len(&self, ending: bool) -> usize {
        self.sources
            .values()
            .filter(|s| match s {
                Source::Loading(_) => true,
                Source::Ending(_) => ending,
                Source::Loaded(buffer) => buffer.strong_count() > 0,
            })
            .count()
    }

    /// The sound of `key` if it is on the platform, or the load to wait for.
    fn existing(
        &mut self,
        key: &str,
        executor: &Rc<Executor>,
    ) -> Option<Result<Rc<Buffer>, Rc<Pending>>> {
        match self.sources.get(key)? {
            Source::Loaded(buffer) => buffer.upgrade().map(Ok),
            Source::Loading(pending) => Some(Err(pending.clone())),
            // Held again: its timer goes, and what plays goes on.
            &Source::Ending(Ending { decoded, ends, .. }) => {
                let buffer = Rc::new(Buffer {
                    decoded,
                    key: key.to_owned(),
                    ends: Cell::new(Some(ends)),
                    executor: Rc::downgrade(executor),
                });
                let loaded = Source::Loaded(Rc::downgrade(&buffer));
                self.sources.insert(key.to_owned(), loaded);
                Some(Ok(buffer))
            }
        }
    }

    /// Takes the sound that ends first among those playing to their end.
    fn take_ending(&mut self) -> Option<Decoded> {
        let (key, _) = self
            .sources
            .iter()
            .filter_map(|(key, source)| match source {
                Source::Ending(ending) => Some((key, ending.ends)),
                _ => None,
            })
            .min_by_key(|(_, ends)| *ends)?;
        let key = key.clone();
        self.end(&key)
    }

    /// Takes the sound of `key` if it plays to its end.
    fn end(&mut self, key: &str) -> Option<Decoded> {
        if !matches!(self.sources.get(key), Some(Source::Ending(_))) {
            return None;
        }
        match self.sources.remove(key) {
            Some(Source::Ending(ending)) => {
                self.decoded = self.decoded.saturating_sub(ending.decoded.bytes);
                Some(ending.decoded)
            }
            _ => None,
        }
    }

    /// Makes room for a sound loading of `bytes` decoded, taking the sounds
    /// that play to their end as far as needed (they are the caller's to
    /// unload, in order): nothing holds them, so they never keep a load out.
    /// `None` when that is not enough; then none is taken.
    fn make_room(&mut self, bytes: u64) -> Option<Vec<Decoded>> {
        if self.len(false) > MAX_SOUNDS {
            return None;
        }
        let ending: u64 = self
            .sources
            .values()
            .map(|source| match source {
                Source::Ending(ending) => ending.decoded.bytes,
                _ => 0,
            })
            .sum();
        if self.decoded.saturating_sub(ending).saturating_add(bytes) > MAX_DECODED_BYTES {
            return None;
        }
        let mut taken = Vec::new();
        while self.decoded.saturating_add(bytes) > MAX_DECODED_BYTES || self.len(true) > MAX_SOUNDS
        {
            taken.push(self.take_ending()?);
        }
        Some(taken)
    }
}

/// A load in flight that later loads of the same source wait for.
#[derive(Default)]
struct Pending {
    result: RefCell<Option<Result<Rc<Buffer>, AudioFailure>>>,
    wakers: RefCell<Vec<Waker>>,
}

impl Pending {
    fn finish(&self, result: Result<Rc<Buffer>, AudioFailure>) {
        *self.result.borrow_mut() = Some(result);
        for waker in self.wakers.take() {
            waker.wake();
        }
    }
}

/// A sound's decoded audio on the platform.
#[derive(Clone, Copy)]
struct Decoded {
    id: u32,
    duration: Duration,
    bytes: u64,
}

impl Decoded {
    fn unload(self, executor: &Executor) {
        executor.act(Action::Audio(AudioAction::Command(AudioCommand::Unload {
            id: self.id,
        })));
    }
}

/// One decoded sound, held by the [`Sound`]s over it. When the last goes it
/// is unloaded, at once if nothing plays, else when its last play ended
/// ([`Ending`]).
struct Buffer {
    decoded: Decoded,
    key: String,
    /// When its last play ended, if it was not stopped since.
    ends: Cell<Option<Instant>>,
    executor: Weak<Executor>,
}

impl Drop for Buffer {
    fn drop(&mut self) {
        let Some(executor) = self.executor.upgrade() else {
            return;
        };
        let ends = self.ends.get().filter(|ends| *ends > crate::time::now());
        let known = matches!(
            executor.sounds.borrow().sources.get(&self.key),
            Some(Source::Loaded(_))
        );
        if let Some(ends) = ends
            && known
        {
            let timer = end_at(&executor, self.key.clone(), ends);
            executor.sounds.borrow_mut().sources.insert(
                self.key.clone(),
                Source::Ending(Ending {
                    decoded: self.decoded,
                    ends,
                    _timer: timer,
                }),
            );
            return;
        }
        let mut sounds = executor.sounds.borrow_mut();
        sounds.decoded = sounds.decoded.saturating_sub(self.decoded.bytes);
        if known {
            sounds.sources.remove(&self.key);
        }
        drop(sounds);
        self.decoded.unload(&executor);
    }
}

/// Unloads the sound of `key` at `ends` if it still plays to its end then.
fn end_at(executor: &Rc<Executor>, key: String, ends: Instant) -> Task<()> {
    let weak = Rc::downgrade(executor);
    super::task::spawn_scoped(executor, async move {
        super::timer_until(ends).await;
        if let Some(executor) = weak.upgrade() {
            let ended = executor.sounds.borrow_mut().end(&key);
            if let Some(decoded) = ended {
                decoded.unload(&executor);
            }
        }
    })
}

/// Whether sound plays here (TS: `Sound.available()`): the platform plays
/// sound, or the embedding app gave the core its own audio stack. To await
/// in a task.
pub fn audio_available() -> super::Answer<bool> {
    let (answer, slot) = super::Answer::new();
    executor().act(Action::Audio(AudioAction::Available(slot)));
    answer
}

/// What a sound is loaded from ([`load_sound`]; TS: `Sound.load`'s
/// `string | Uint8Array`): where its file is, or the file's bytes.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum SoundSource {
    /// A bundled asset (`asset!(...)`'s `uri`), a relative path, `file:`,
    /// `data:`, an `http(s)` URL or, on Android, a MediaStore item
    /// (`content://media/…`).
    Url(String),
    /// The encoded bytes of a sound file (WAV, AAC, MP3, ...): one the app
    /// embeds (`include_bytes!`) or makes. Its format is read from the
    /// bytes; equal bytes share one decoded sound.
    Bytes(ImageData),
}

impl From<&str> for SoundSource {
    fn from(src: &str) -> Self {
        Self::Url(src.to_owned())
    }
}

impl From<&String> for SoundSource {
    fn from(src: &String) -> Self {
        Self::Url(src.clone())
    }
}

impl From<String> for SoundSource {
    fn from(src: String) -> Self {
        Self::Url(src)
    }
}

impl From<ImageData> for SoundSource {
    fn from(bytes: ImageData) -> Self {
        Self::Bytes(bytes)
    }
}

impl From<Vec<u8>> for SoundSource {
    fn from(bytes: Vec<u8>) -> Self {
        Self::Bytes(ImageData::new(bytes))
    }
}

impl From<&'static [u8]> for SoundSource {
    fn from(bytes: &'static [u8]) -> Self {
        Self::Bytes(ImageData::new(bytes))
    }
}

impl<const N: usize> From<&'static [u8; N]> for SoundSource {
    fn from(bytes: &'static [u8; N]) -> Self {
        Self::Bytes(ImageData::new(bytes.as_slice()))
    }
}

/// Loads a sound (TS: `Sound.load`), to await in a task: its bytes (read
/// from a bundled asset, a relative path, `file:`, `data:`, `http(s)` or an
/// Android MediaStore item, or given) decoded by the platform into memory, so [`Sound::play`] starts at
/// once. Loading a source (or bytes) this engine has loaded already shares
/// its decoded audio. Fails when the app's capabilities do not grant
/// `audio` (or `network` for a remote source, `mediaLibrary` for a
/// MediaStore item), past the engine's limits
/// ([`crate::audio`]'s), when the bytes cannot be read or decoded, and
/// where nothing plays sound.
pub async fn load_sound(src: impl Into<SoundSource>) -> Result<Sound, AudioFailure> {
    let executor = executor();
    let src = src.into();
    // Before any byte is read (the core checks again, and alone on the web,
    // where the platform fetches).
    #[cfg(not(target_arch = "wasm32"))]
    let granted = {
        let context = loader::context();
        match &src {
            SoundSource::Url(src) => Some(granted_uri(
                &context.access,
                &context.media_files,
                src,
                asset_uri(src),
            )?),
            SoundSource::Bytes(_) => {
                audio_granted(&context.access)?;
                None
            }
        }
    };
    // Nothing to read for where nothing plays it.
    if !audio_available().await {
        return Err(AudioFailure::new(
            AudioError::Unavailable,
            "nothing plays sound here",
        ));
    }
    let (location, src) = match src {
        SoundSource::Url(src) => {
            // The URL the check granted: the one loaded (the web's
            // platform fetches and checks alone).
            #[cfg(not(target_arch = "wasm32"))]
            let uri = granted.unwrap_or_else(|| asset_uri(&src));
            #[cfg(target_arch = "wasm32")]
            let uri = asset_uri(&src);
            (
                locate(&uri).ok_or_else(|| {
                    AudioFailure::new(AudioError::NotSupported, format!("no sound at `{src}`"))
                })?,
                src,
            )
        }
        SoundSource::Bytes(bytes) => {
            too_big(bytes.len(), "the sound's bytes")?;
            // Named by its format and a digest of its bytes: the decoders
            // that go by a name read the format from it, and equal bytes
            // share one load.
            let name = crate::image::data_key(crate::audio::sniff(&bytes), &bytes);
            (Fetch::Bytes(bytes, name.clone()), name)
        }
    };
    let src = src.as_str();
    let key = location.key();
    // Loaded or loading already: share it.
    let existing = executor.sounds.borrow_mut().existing(&key, &executor);
    match existing {
        Some(Ok(buffer)) => return Ok(Sound::new(buffer)),
        Some(Err(pending)) => return wait(&pending).await.map(Sound::new),
        None => {}
    }
    // The ones that only play to their end give way once this one decoded.
    if executor.sounds.borrow().len(false) >= MAX_SOUNDS {
        return Err(AudioFailure::new(
            AudioError::QuotaExceeded,
            format!("an app loads at most {MAX_SOUNDS} sounds at once"),
        ));
    }
    let pending = Rc::new(Pending::default());
    executor
        .sounds
        .borrow_mut()
        .sources
        .insert(key.clone(), Source::Loading(pending.clone()));
    // Ends the load for the ones waiting on it whatever happens to this
    // task, dropped included.
    let mut guard = LoadGuard {
        pending: pending.clone(),
        executor: Rc::downgrade(&executor),
        key: key.clone(),
        done: false,
    };
    let result = decode(&executor, location, key, src).await;
    guard.done = true;
    {
        let mut sounds = executor.sounds.borrow_mut();
        match &result {
            Ok(buffer) => {
                sounds
                    .sources
                    .insert(buffer.key.clone(), Source::Loaded(Rc::downgrade(buffer)));
            }
            Err(_) => {
                sounds.sources.remove(&guard.key);
            }
        }
    }
    pending.finish(result.clone());
    result.map(Sound::new)
}

/// Ends a load others wait on when its task goes before it finished.
struct LoadGuard {
    pending: Rc<Pending>,
    executor: Weak<Executor>,
    key: String,
    done: bool,
}

impl Drop for LoadGuard {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        if let Some(executor) = self.executor.upgrade() {
            executor.sounds.borrow_mut().sources.remove(&self.key);
        }
        self.pending.finish(Err(AudioFailure::new(
            AudioError::Failed,
            "the load was cancelled",
        )));
    }
}

async fn wait(pending: &Pending) -> Result<Rc<Buffer>, AudioFailure> {
    std::future::poll_fn(|cx| match &*pending.result.borrow() {
        Some(result) => Poll::Ready(result.clone()),
        None => {
            pending.wakers.borrow_mut().push(cx.waker().clone());
            Poll::Pending
        }
    })
    .await
}

/// Refuses sound to an app whose capabilities do not grant `audio`.
#[cfg(not(target_arch = "wasm32"))]
fn audio_granted(access: &crate::access::Access) -> Result<(), AudioFailure> {
    if access.allows_audio() {
        return Ok(());
    }
    Err(AudioFailure::refused(
        "audio",
        "sound is not granted: add `\"audio\": true` to capabilities in nsh.json",
    ))
}

/// What a sound loads from `uri` (`src` as the loader names it), if the app
/// may load it: the URL the check granted (`Access::media_url`).
#[cfg(not(target_arch = "wasm32"))]
fn granted_uri(
    access: &crate::access::Access,
    files: &crate::access::MediaFiles,
    src: &str,
    uri: String,
) -> Result<String, AudioFailure> {
    audio_granted(access)?;
    match access.media_url(&uri, None, Some(files)) {
        Some(std::borrow::Cow::Owned(granted)) => Ok(granted),
        Some(std::borrow::Cow::Borrowed(_)) => Ok(uri),
        None => {
            let capability = crate::access::media_capability(&uri, None);
            Err(AudioFailure::refused(
                capability,
                format!(
                    "`{src}` is not granted by capabilities.{capability}: {}",
                    crate::access::media_grant_advice(&uri, None)
                ),
            ))
        }
    }
}

/// `src` as the loader names it: a relative path is the app's asset.
fn asset_uri(src: &str) -> String {
    let has_scheme = src
        .split_once(':')
        .is_some_and(|(scheme, _)| !scheme.is_empty() && !scheme.contains('/'));
    if has_scheme || src.starts_with('/') {
        src.to_owned()
    } else {
        format!("asset:/{}", src.trim_start_matches("./"))
    }
}

/// Where a sound's bytes come from.
enum Fetch {
    /// Read here, through the image loader.
    #[cfg(not(target_arch = "wasm32"))]
    Read(Location),
    /// A `data:` URI's bytes, decoded here.
    Data(String),
    /// Bytes the app gave, and the name they go by.
    Bytes(ImageData, String),
    /// Fetched by the platform from this URL, which the core checked: on
    /// the web an `asset:/` URI or an `http(s)` URL (the browser fetches,
    /// and the image loader has no threads); elsewhere an Android
    /// MediaStore item (`content://media/…`), which only the platform's
    /// provider reads.
    Url(String),
}

impl Fetch {
    fn key(&self) -> String {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Fetch::Read(location) => location.key(),
            Fetch::Data(uri) => uri.clone(),
            Fetch::Bytes(_, name) => name.clone(),
            Fetch::Url(url) => url.clone(),
        }
    }
}

/// Where `uri`'s bytes come from: inline bytes are decoded everywhere,
/// a MediaStore item read by the platform (Android's provider), other
/// sources read by the image loader, or on the web fetched by the browser.
fn locate(uri: &str) -> Option<Fetch> {
    if uri.starts_with("data:") {
        return Some(Fetch::Data(uri.to_owned()));
    }
    #[cfg(target_arch = "wasm32")]
    return Some(Fetch::Url(uri.to_owned()));
    #[cfg(not(target_arch = "wasm32"))]
    if crate::access::is_media_store(uri) {
        return Some(Fetch::Url(uri.to_owned()));
    }
    #[cfg(not(target_arch = "wasm32"))]
    loader::context().resolve(uri).map(Fetch::Read)
}

/// Refuses encoded bytes past [`MAX_SOUND_BYTES`]; `what` names them.
fn too_big(len: usize, what: &str) -> Result<(), AudioFailure> {
    if len > MAX_SOUND_BYTES {
        return Err(AudioFailure::new(
            AudioError::QuotaExceeded,
            format!("{what} is {len} bytes: a sound is at most {MAX_SOUND_BYTES}"),
        ));
    }
    Ok(())
}

/// Has the platform decode the sound (its bytes read here first, or
/// fetched by the platform) and checks what it reports against the
/// engine's limits.
async fn decode(
    executor: &Rc<Executor>,
    fetch: Fetch,
    key: String,
    src: &str,
) -> Result<Rc<Buffer>, AudioFailure> {
    let id = crate::audio::ids();
    let fetch_url = match &fetch {
        Fetch::Url(url) => url.clone(),
        _ => String::new(),
    };
    let bytes = match fetch {
        #[cfg(not(target_arch = "wasm32"))]
        Fetch::Read(location) => Some(read(location).await?),
        Fetch::Data(uri) => Some(
            crate::image::decode_data_uri(&uri)
                .map(|(_, bytes)| ImageData::from(bytes))
                .map_err(|message| AudioFailure::new(AudioError::NotSupported, message))?,
        ),
        Fetch::Bytes(bytes, _) => Some(bytes),
        Fetch::Url(_) => None,
    };
    let command = match (bytes, fetch_url) {
        (Some(bytes), _) => {
            too_big(bytes.len(), &format!("`{src}`"))?;
            AudioCommand::Load {
                id,
                bytes,
                hint: src.to_owned(),
                max_duration: MAX_SOUND_DURATION,
            }
        }
        (None, url) => AudioCommand::LoadUrl {
            id,
            url,
            max_bytes: MAX_SOUND_BYTES,
            max_duration: MAX_SOUND_DURATION,
        },
    };
    let (sink, mut events) = crate::audio::channel();
    executor.act(Action::Audio(AudioAction::Open {
        command,
        sink,
        blob: None,
    }));
    let mut unload = UnloadGuard {
        executor: Rc::downgrade(executor),
        id,
        armed: true,
    };
    let event = std::future::poll_fn(|cx| events.poll_next(cx)).await;
    match event {
        Some(AudioEvent::Loaded {
            duration,
            bytes,
            truncated,
        }) => {
            if truncated || duration > MAX_SOUND_DURATION {
                return Err(AudioFailure::new(
                    AudioError::QuotaExceeded,
                    format!(
                        "`{src}` is longer than {} s: play it with an AudioPlayer",
                        MAX_SOUND_DURATION.as_secs()
                    ),
                ));
            }
            let room = executor.sounds.borrow_mut().make_room(bytes);
            let Some(ending) = room else {
                return Err(AudioFailure::new(
                    AudioError::QuotaExceeded,
                    format!(
                        "the sounds loaded would take more than {MAX_DECODED_BYTES} bytes decoded"
                    ),
                ));
            };
            for decoded in ending {
                decoded.unload(executor);
            }
            executor.sounds.borrow_mut().decoded += bytes;
            let buffer = Rc::new(Buffer {
                decoded: Decoded {
                    id,
                    duration,
                    bytes,
                },
                key,
                ends: Cell::new(None),
                executor: Rc::downgrade(executor),
            });
            unload.disarm();
            Ok(buffer)
        }
        Some(AudioEvent::Failed { error, message }) => Err(AudioFailure::new(error, message)),
        Some(other) => Err(AudioFailure::new(
            AudioError::Failed,
            format!("the platform answered a load with {other:?}"),
        )),
        // The core refused it: the sink said why before it closed.
        None => {
            unload.disarm();
            Err(AudioFailure::new(
                AudioError::Failed,
                "the sound did not load",
            ))
        }
    }
}

/// Unloads a sound whose decode did not hand off to a [`Buffer`] (including
/// when its task is dropped while waiting on the platform).
struct UnloadGuard {
    executor: Weak<Executor>,
    id: u32,
    armed: bool,
}

impl UnloadGuard {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for UnloadGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if let Some(executor) = self.executor.upgrade() {
            executor.act(Action::Audio(AudioAction::Command(AudioCommand::Unload {
                id: self.id,
            })));
        }
    }
}

/// `location`'s bytes through the image loader (its limits, cache and
/// redirect checks), read on its threads.
#[cfg(not(target_arch = "wasm32"))]
async fn read(location: Location) -> Result<ImageData, AudioFailure> {
    type Slot = Arc<Mutex<(Option<Result<ImageData, String>>, Option<Waker>)>>;
    let slot: Slot = Arc::default();
    let remote = matches!(location, Location::Url(_));
    let context = loader::context();
    let ticket = loader::loader().read(location, &context, Priority::Normal, None, {
        let slot = slot.clone();
        Box::new(move |result| {
            let waker = {
                let mut slot = slot.lock().expect("sound read");
                slot.0 = Some(result);
                slot.1.take()
            };
            if let Some(waker) = waker {
                waker.wake();
            }
        })
    });
    let result = std::future::poll_fn(|cx| {
        let mut slot = slot.lock().expect("sound read");
        match slot.0.take() {
            Some(result) => Poll::Ready(result),
            None => {
                slot.1 = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    })
    .await;
    drop(ticket);
    result.map_err(|message| {
        let error = if remote {
            AudioError::Network
        } else {
            AudioError::NotSupported
        };
        AudioFailure::new(error, message)
    })
}

/// A sound loaded into memory ([`load_sound`]): play it any number of
/// times, overlapping. With the last `Sound` over its source its decoded
/// audio is freed, once its plays ended: call [`Sound::stop`] first to end
/// them.
#[derive(Clone)]
pub struct Sound {
    buffer: Rc<Buffer>,
}

impl std::fmt::Debug for Sound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sound")
            .field("id", &self.buffer.decoded.id)
            .field("duration", &self.buffer.decoded.duration)
            .finish()
    }
}

impl Sound {
    fn new(buffer: Rc<Buffer>) -> Self {
        Self { buffer }
    }

    /// How long it plays.
    pub fn duration(&self) -> Duration {
        self.buffer.decoded.duration
    }

    /// Plays it over the voices playing, at `volume` (0 to 1) and `rate`
    /// (0.5 to 2), clamped. Nothing is reported: a muted device or a voice
    /// the platform drops is silence, not an error.
    pub fn play(&self, volume: f32, rate: f32) {
        let volume = if volume.is_nan() {
            1.0
        } else {
            volume.clamp(0.0, 1.0)
        };
        let rate = if rate.is_nan() {
            1.0
        } else {
            rate.clamp(0.5, 2.0)
        };
        // A platform that does not know its length says 0.
        let length = match self.duration() {
            Duration::ZERO => MAX_SOUND_DURATION,
            length => length,
        };
        let ends = crate::time::now() + length.div_f32(rate) + PLAY_LATENCY;
        // One at a slower rate may still play after it.
        self.buffer.ends.set(self.buffer.ends.get().max(Some(ends)));
        self.act(AudioCommand::Play {
            id: self.buffer.decoded.id,
            volume,
            rate,
        });
    }

    /// Stops every voice of it.
    pub fn stop(&self) {
        self.buffer.ends.set(None);
        self.act(AudioCommand::Stop {
            id: self.buffer.decoded.id,
        });
    }

    /// Lets it go for JS's `dispose()`: with the last `Sound` over its
    /// source its plays end now.
    pub(crate) fn dispose(self) {
        if Rc::strong_count(&self.buffer) == 1 {
            self.buffer.ends.set(None);
        }
    }

    /// Lets it go, its plays under way going on; what ends them after.
    pub(crate) fn release(self) -> Released {
        Released {
            id: self.buffer.decoded.id,
            key: self.buffer.key.clone(),
            executor: self.buffer.executor.clone(),
        }
    }

    fn act(&self, command: AudioCommand) {
        if let Some(executor) = self.buffer.executor.upgrade() {
            executor.act(Action::Audio(AudioAction::Command(command)));
        }
    }
}

/// A [`Sound`] let go by its owner whose JS object lives on
/// ([`Sound::release`]).
pub(crate) struct Released {
    id: u32,
    key: String,
    executor: Weak<Executor>,
}

impl Released {
    /// Ends the plays that go on since it was let go, unless another
    /// [`Sound`] took its source up.
    pub(crate) fn stop(&self) {
        let Some(executor) = self.executor.upgrade() else {
            return;
        };
        let ended = {
            let mut sounds = executor.sounds.borrow_mut();
            match sounds.sources.get(&self.key) {
                Some(Source::Ending(ending)) if ending.decoded.id == self.id => {
                    sounds.end(&self.key)
                }
                _ => None,
            }
        };
        if let Some(decoded) = ended {
            decoded.unload(&executor);
        }
    }
}

/// Where a player is ([`AudioPlayer::state`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum PlayerState {
    /// Nothing asked yet, or failed and waiting to be told again.
    #[default]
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

/// A player of long audio (TS: `AudioPlayer`; [`audio_player`]): streamed
/// from its source as it plays. Closed when dropped.
pub struct AudioPlayer {
    id: u32,
    events: AudioEvents,
    executor: Weak<Executor>,
    settings: Cell<PlayerSettings>,
}

impl std::fmt::Debug for AudioPlayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioPlayer")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// Makes a player of `src` (a bundled asset, a relative path, `file:`,
/// `data:` or `http(s)`; a `blob:` URL is the TS `AudioPlayer`'s alone),
/// loading nothing until [`AudioPlayer::play`] or
/// [`AudioPlayer::preload`]. Its events come from [`AudioPlayer::next`];
/// the first is [`AudioEvent::Failed`] (and then nothing) when the app's
/// capabilities do not grant `audio` or the source, or where nothing plays
/// sound.
pub fn audio_player(src: &str, settings: PlayerSettings) -> AudioPlayer {
    audio_player_with(src, settings, None)
}

/// [`audio_player`] with the media type and bytes of the `blob:` URL `src`,
/// which only the app's VM resolves.
pub(crate) fn audio_player_with(
    src: &str,
    settings: PlayerSettings,
    blob: Option<(String, ImageData)>,
) -> AudioPlayer {
    let executor = executor();
    let id = crate::audio::ids();
    let (sink, events) = crate::audio::channel();
    executor.act(Action::Audio(AudioAction::Open {
        command: AudioCommand::Open {
            id,
            src: asset_uri(src),
            settings,
        },
        sink,
        blob,
    }));
    AudioPlayer {
        id,
        events,
        executor: Rc::downgrade(&executor),
        settings: Cell::new(settings),
    }
}

impl AudioPlayer {
    /// Its next event; `None` once it is closed.
    pub async fn next(&mut self) -> Option<AudioEvent> {
        std::future::poll_fn(|cx| self.poll_next(cx)).await
    }

    /// Polls for its next event ([`Self::next`]).
    pub fn poll_next(&mut self, cx: &mut std::task::Context<'_>) -> Poll<Option<AudioEvent>> {
        self.events.poll_next(cx)
    }

    /// Plays from where it is, loading first if needed.
    pub fn play(&self) {
        self.act(AudioCommand::Resume { id: self.id });
    }

    /// Starts loading without playing.
    pub fn preload(&self) {
        self.act(AudioCommand::Preload { id: self.id });
    }

    /// Pauses.
    pub fn pause(&self) {
        self.act(AudioCommand::Pause { id: self.id });
    }

    /// Moves to `position` (clamped to its duration).
    pub fn seek(&self, position: Duration) {
        self.act(AudioCommand::Seek {
            id: self.id,
            position,
        });
    }

    /// Its settings.
    pub fn settings(&self) -> PlayerSettings {
        self.settings.get()
    }

    /// Changes its settings (volume and rate clamped to their ranges, a NaN
    /// one taken as the default, as [`Sound::play`] does).
    pub fn set_settings(&self, mut settings: PlayerSettings) {
        // `f32::clamp` passes NaN through, and a NaN never equals itself.
        if settings.volume.is_nan() {
            settings.volume = 1.0;
        }
        if settings.rate.is_nan() {
            settings.rate = 1.0;
        }
        settings.volume = settings.volume.clamp(0.0, 1.0);
        settings.rate = settings.rate.clamp(0.5, 2.0);
        if settings == self.settings.get() {
            return;
        }
        self.settings.set(settings);
        self.act(AudioCommand::Set {
            id: self.id,
            settings,
        });
    }

    /// Stops it and frees what plays it; nothing comes after.
    pub fn close(&self) {
        self.act(AudioCommand::Close { id: self.id });
    }

    fn act(&self, command: AudioCommand) {
        if let Some(executor) = self.executor.upgrade() {
            executor.act(Action::Audio(AudioAction::Command(command)));
        }
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::asset_uri;

    /// A NaN volume or rate is the default, not stored: it would reach the
    /// platform unclamped and never equal the settings it replaces.
    #[test]
    fn nan_settings_are_the_default() {
        use super::{AudioPlayer, PlayerSettings, Weak};
        let (_sink, events) = crate::audio::channel();
        let player = AudioPlayer {
            id: 0,
            events,
            executor: Weak::new(),
            settings: std::cell::Cell::new(PlayerSettings::default()),
        };
        player.set_settings(PlayerSettings {
            volume: f32::NAN,
            rate: f32::NAN,
            ..PlayerSettings::default()
        });
        assert_eq!(player.settings(), PlayerSettings::default());
        player.set_settings(PlayerSettings {
            volume: 7.0,
            rate: 0.0,
            ..PlayerSettings::default()
        });
        assert_eq!(
            (player.settings().volume, player.settings().rate),
            (1.0, 0.5)
        );
    }

    #[test]
    fn relative_paths_are_assets() {
        assert_eq!(asset_uri("sounds/click.wav"), "asset:/sounds/click.wav");
        assert_eq!(asset_uri("./click.wav"), "asset:/click.wav");
        assert_eq!(asset_uri("asset:/click.wav"), "asset:/click.wav");
        assert_eq!(asset_uri("https://a.com/x.mp3"), "https://a.com/x.mp3");
        assert_eq!(
            asset_uri("data:audio/wav;base64,AA"),
            "data:audio/wav;base64,AA"
        );
        assert_eq!(asset_uri("/tmp/x.wav"), "/tmp/x.wav");
    }

    /// A sound loads the URL the check granted, as WHATWG's parser reads
    /// the source.
    #[test]
    fn sounds_load_the_url_the_check_granted() {
        use super::granted_uri;
        let access = crate::access::Access {
            declared: crate::access::Capabilities::from_json(&serde_json::json!({
                "audio": true,
                "network": { "http": [{ "host": "example.com", "pathPrefix": "/public" }] }
            }))
            .unwrap(),
            granted: None,
        };
        let files = crate::access::MediaFiles::default();
        let load =
            |src: &str| granted_uri(&access, &files, src, asset_uri(src)).map_err(|f| f.error);
        assert_eq!(
            load("https://EXAMPLE.com/private/../public/a.wav"),
            Ok("https://example.com/public/a.wav".to_owned())
        );
        assert!(load("https://example.com/public/../private/a.wav").is_err());
        assert!(load("https://example.com/public/%2e%2e/private/a.wav").is_err());
        assert!(load("//example.com/public/a.wav").is_err());
        assert_eq!(load("click.wav"), Ok("asset:/click.wav".to_owned()));
    }

    /// A local sound is read under `capabilities.fs.read`, and a refusal
    /// says so.
    #[cfg(unix)]
    #[test]
    fn local_sounds_need_an_fs_read_grant() {
        use super::granted_uri;
        let base =
            std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, std::path::PathBuf::from);
        let dir = base.join(format!("sound-files-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sounds")).unwrap();
        let dir = crate::access::canonicalize(&dir).unwrap();
        let sounds = dir.join("sounds").to_str().unwrap().to_owned();
        let access = crate::access::Access {
            declared: crate::access::Capabilities::from_json(
                &serde_json::json!({ "audio": true, "fs": { "read": [sounds.clone()] } }),
            )
            .unwrap(),
            granted: None,
        };
        let files = crate::access::MediaFiles::new(
            &access,
            None,
            &crate::access::TrustedPaths::default(),
            true,
        );
        let load = |src: &str| granted_uri(&access, &files, src, asset_uri(src));
        assert_eq!(
            load(&format!("{sounds}/x/../a.wav")).ok(),
            Some(format!("{sounds}/a.wav"))
        );
        let refused = load(&format!("{sounds}/../b.wav")).unwrap_err();
        assert!(
            refused.message.contains("capabilities.fs"),
            "{}",
            refused.message
        );
        // A relative path is a bundled file, which stays in the app's files.
        assert_eq!(
            load("sfx/click.wav").ok(),
            Some("asset:/sfx/click.wav".to_owned())
        );
        assert!(load("../outside.wav").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// When active sounds already exceed `MAX_SOUNDS` (for example, an `Ending`
    /// sound was promoted back to `Loaded` while loads were in flight),
    /// `make_room` fails upfront without evicting any `Ending` entry or losing
    /// its unload timer.
    #[test]
    fn make_room_rejects_over_slot_limit_without_evicting_ending() {
        use std::{
            cell::Cell,
            rc::Rc,
            time::{Duration, SystemTime},
        };

        use super::{
            Action, AudioAction, AudioCommand, Buffer, Decoded, Ending, Executor, MAX_SOUNDS,
            Pending, Source, end_at,
        };

        let clock = crate::time::Clock::manual(SystemTime::UNIX_EPOCH);
        let _time = clock.enter();
        let executor = Rc::new(Executor::default());
        let runtime = super::super::Runtime::default();
        runtime.set_services(executor.clone());
        let _entered = runtime.enter();

        let mut held = Vec::new();
        {
            let mut sounds = executor.sounds.borrow_mut();
            for i in 0..(MAX_SOUNDS - 2) {
                let key = format!("loaded-{i}");
                let buffer = Rc::new(Buffer {
                    decoded: Decoded {
                        id: (i as u32) + 1,
                        duration: Duration::from_millis(100),
                        bytes: 1_000,
                    },
                    key: key.clone(),
                    ends: Cell::new(None),
                    executor: Rc::downgrade(&executor),
                });
                sounds
                    .sources
                    .insert(key, Source::Loaded(Rc::downgrade(&buffer)));
                sounds.decoded += 1_000;
                held.push(buffer);
            }
            for i in 0..2 {
                let key = format!("ending-{i}");
                let ends = clock.now() + Duration::from_secs((i as u64) + 1);
                let timer = end_at(&executor, key.clone(), ends);
                sounds.sources.insert(
                    key,
                    Source::Ending(Ending {
                        decoded: Decoded {
                            id: 1_000 + (i as u32),
                            duration: Duration::from_millis(200),
                            bytes: 2_000,
                        },
                        ends,
                        _timer: timer,
                    }),
                );
                sounds.decoded += 2_000;
            }
            for i in 0..2 {
                sounds.sources.insert(
                    format!("loading-{i}"),
                    Source::Loading(Rc::new(Pending::default())),
                );
            }
            assert_eq!(sounds.len(false), MAX_SOUNDS);
            assert_eq!(sounds.len(true), MAX_SOUNDS + 2);
        }

        assert!(executor.poll_ready());
        assert_eq!(executor.task_count(), 2);

        // Reloading `ending-0` promotes it to `Loaded`, pushing active count to
        // `MAX_SOUNDS + 1` while `ending-1` stays `Ending`.
        let promoted = executor
            .sounds
            .borrow_mut()
            .existing("ending-0", &executor)
            .expect("ending-0 exists")
            .ok()
            .expect("ending-0 promotes to Loaded");
        held.push(promoted);

        let decoded_before = executor.sounds.borrow().decoded;
        assert_eq!(executor.sounds.borrow().len(false), MAX_SOUNDS + 1);
        assert_eq!(executor.sounds.borrow().len(true), MAX_SOUNDS + 2);
        assert_eq!(executor.task_count(), 1);

        // `make_room` rejects upfront without touching `ending-1`, its decoded
        // byte accounting, or its unload timer.
        assert!(executor.sounds.borrow_mut().make_room(500).is_none());
        {
            let sounds = executor.sounds.borrow();
            assert_eq!(sounds.decoded, decoded_before);
            assert!(matches!(
                sounds.sources.get("ending-1"),
                Some(Source::Ending(_))
            ));
        }
        assert_eq!(executor.task_count(), 1);

        let due = executor.next_timer().expect("ending-1 timer remains armed");
        clock.advance_to(due);
        executor.fire_timers(due);
        assert!(executor.poll_ready());
        assert!(!executor.sounds.borrow().sources.contains_key("ending-1"));
        let unloaded: Vec<u32> = executor
            .take_actions()
            .into_iter()
            .filter_map(|action| match action {
                Action::Audio(AudioAction::Command(AudioCommand::Unload { id })) => Some(id),
                _ => None,
            })
            .collect();
        assert_eq!(unloaded, vec![1_001]);

        drop(held);
    }

    /// Dropping `decode()` while awaiting the platform's response emits
    /// `AudioCommand::Unload` for the opened sound ID.
    #[test]
    fn cancelled_decode_unloads_opened_sound() {
        use std::{
            future::Future,
            rc::Rc,
            task::{Context, Poll, Waker},
        };

        use super::{Action, AudioAction, AudioCommand, Executor, Fetch, decode};
        use crate::image::ImageData;

        let executor = Rc::new(Executor::default());
        let mut future = Box::pin(decode(
            &executor,
            Fetch::Bytes(
                ImageData::new(b"RIFF\0\0\0\0WAVE".as_slice()),
                "click".into(),
            ),
            "click".into(),
            "click.wav",
        ));

        let mut cx = Context::from_waker(Waker::noop());
        assert!(matches!(future.as_mut().poll(&mut cx), Poll::Pending));

        let actions = executor.take_actions();
        assert_eq!(actions.len(), 1);
        let (opened_id, _sink) = match actions.into_iter().next().unwrap() {
            Action::Audio(AudioAction::Open {
                command: AudioCommand::Load { id, .. },
                sink,
                ..
            }) => (id, sink),
            _ => panic!("expected AudioAction::Open with Load"),
        };

        drop(future);

        let after = executor.take_actions();
        assert_eq!(after.len(), 1);
        assert!(matches!(
            after.into_iter().next().unwrap(),
            Action::Audio(AudioAction::Command(AudioCommand::Unload { id })) if id == opened_id
        ));
    }

    /// A successful `decode()` disarms its unload guard and hands ownership to
    /// `Buffer`, so `AudioCommand::Unload` is sent only when the `Buffer` drops.
    #[test]
    fn successful_decode_disarms_guard_and_hands_ownership_to_buffer() {
        use std::{
            future::Future,
            rc::Rc,
            task::{Context, Poll, Waker},
            time::Duration,
        };

        use super::{Action, AudioAction, AudioCommand, AudioEvent, Executor, Fetch, decode};
        use crate::image::ImageData;

        let executor = Rc::new(Executor::default());
        let mut future = Box::pin(decode(
            &executor,
            Fetch::Bytes(
                ImageData::new(b"RIFF\0\0\0\0WAVE".as_slice()),
                "ding".into(),
            ),
            "ding".into(),
            "ding.wav",
        ));

        let mut cx = Context::from_waker(Waker::noop());
        assert!(matches!(future.as_mut().poll(&mut cx), Poll::Pending));

        let actions = executor.take_actions();
        assert_eq!(actions.len(), 1);
        let (opened_id, sink) = match actions.into_iter().next().unwrap() {
            Action::Audio(AudioAction::Open {
                command: AudioCommand::Load { id, .. },
                sink,
                ..
            }) => (id, sink),
            _ => panic!("expected AudioAction::Open with Load"),
        };

        assert!(sink.send(AudioEvent::Loaded {
            duration: Duration::from_millis(250),
            bytes: 4_096,
            truncated: false,
        }));

        let buffer = match future.as_mut().poll(&mut cx) {
            Poll::Ready(Ok(buffer)) => buffer,
            Poll::Ready(Err(err)) => panic!("expected Ok(Buffer), got Err({err})"),
            Poll::Pending => panic!("expected decode to complete"),
        };
        drop(future);

        assert!(executor.take_actions().is_empty());
        assert_eq!(executor.sounds.borrow().decoded, 4_096);

        drop(buffer);
        assert_eq!(executor.sounds.borrow().decoded, 0);
        let after = executor.take_actions();
        assert_eq!(after.len(), 1);
        assert!(matches!(
            after.into_iter().next().unwrap(),
            Action::Audio(AudioAction::Command(AudioCommand::Unload { id })) if id == opened_id
        ));
    }

    /// When the core refuses/closes the open channel without sending an event,
    /// `decode()` disarms its unload guard and emits no redundant `Unload`.
    #[test]
    fn closed_sink_disarms_decode_unload_guard() {
        use std::{
            future::Future,
            rc::Rc,
            task::{Context, Poll, Waker},
        };

        use super::{Action, AudioAction, AudioCommand, AudioError, Executor, Fetch, decode};
        use crate::image::ImageData;

        let executor = Rc::new(Executor::default());
        let mut future = Box::pin(decode(
            &executor,
            Fetch::Bytes(
                ImageData::new(b"RIFF\0\0\0\0WAVE".as_slice()),
                "closed".into(),
            ),
            "closed".into(),
            "closed.wav",
        ));

        let mut cx = Context::from_waker(Waker::noop());
        assert!(matches!(future.as_mut().poll(&mut cx), Poll::Pending));

        let actions = executor.take_actions();
        assert_eq!(actions.len(), 1);
        let sink = match actions.into_iter().next().unwrap() {
            Action::Audio(AudioAction::Open {
                command: AudioCommand::Load { .. },
                sink,
                ..
            }) => sink,
            _ => panic!("expected AudioAction::Open with Load"),
        };

        sink.close();
        let err = match future.as_mut().poll(&mut cx) {
            Poll::Ready(Err(err)) => err,
            Poll::Ready(Ok(_)) => panic!("expected Err when sink closes"),
            Poll::Pending => panic!("expected decode to complete"),
        };
        drop(future);

        assert_eq!(err.error, AudioError::Failed);
        assert!(executor.take_actions().is_empty());
    }
}
