//! System media controls on Apple platforms (`Command::MediaSession`, `nsh`'s
//! `MediaSession`): `MPNowPlayingInfoCenter` and `MPRemoteCommandCenter` from
//! the MediaPlayer framework, dynamically loaded and shared by macOS and iOS.

use std::{
    cell::{Cell, RefCell},
    ffi::{CStr, c_void},
    rc::Rc,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

use block2::RcBlock;
use nsh_core::{
    EventKind, ImageSource, ROOT_ID,
    media_session::{
        MediaMetadata, MediaSessionAction, MediaSessionActions, MediaSessionCommand,
        MediaSessionPlaybackState,
    },
};
use nsh_engine::EngineControl;
use objc2::{
    msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject, Bool},
};
use objc2_core_foundation::{CFRetained, CGSize};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSDictionary, NSNumber, NSString};

/// Longest side in pixels requested when loading media session artwork.
#[doc(hidden)]
pub const ARTWORK_PIXELS: u32 = crate::notifications::ICON_PIXELS;

/// `MPRemoteCommandHandlerStatusSuccess`.
const STATUS_SUCCESS: isize = 0;
/// `MPRemoteCommandHandlerStatusCommandFailed`.
const STATUS_FAILED: isize = 200;

/// `MPNowPlayingPlaybackState` values (macOS `MPNowPlayingInfoCenter.playbackState`).
#[cfg(any(target_os = "macos", test))]
const MP_STATE_UNKNOWN: usize = 0;
#[cfg(any(target_os = "macos", test))]
const MP_STATE_PLAYING: usize = 1;
#[cfg(any(target_os = "macos", test))]
const MP_STATE_PAUSED: usize = 2;
#[cfg(any(target_os = "macos", test))]
const MP_STATE_STOPPED: usize = 3;

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
struct ActiveCenter {
    owner: u64,
    targets: Vec<CommandTarget>,
}

thread_local! {
    /// Which [`Session`] currently owns the process-wide Now Playing and
    /// `MPRemoteCommandCenter` singletons (`0`: none), and its registered
    /// command targets. When a newer session takes over, the previous owner's
    /// command targets are detached immediately so one press never reaches two
    /// surfaces, and an older session dropping later never wipes the newer one.
    static ACTIVE_CENTER: RefCell<ActiveCenter> = RefCell::default();
}

/// One surface's Now Playing and remote command state.
pub struct Session(Rc<RefCell<State>>);

impl Default for Session {
    fn default() -> Self {
        let id = NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed);
        Self(Rc::new(RefCell::new(State {
            id,
            metadata: None,
            artwork_src: None,
            artwork_gen: 0,
            artwork: None,
            playback: MediaSessionPlaybackState::None,
            actions: MediaSessionActions::default(),
            #[cfg(target_os = "ios")]
            activated_playback_category: false,
            #[cfg(target_os = "ios")]
            receiving_remote_events: false,
        })))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.clear();
    }
}

struct CommandTarget {
    command: Retained<AnyObject>,
    target: Retained<AnyObject>,
}

struct CachedArtwork {
    item: Retained<AnyObject>,
}

struct State {
    id: u64,
    metadata: Option<MediaMetadata>,
    artwork_src: Option<String>,
    artwork_gen: u64,
    artwork: Option<CachedArtwork>,
    playback: MediaSessionPlaybackState,
    actions: MediaSessionActions,
    #[cfg(target_os = "ios")]
    activated_playback_category: bool,
    #[cfg(target_os = "ios")]
    receiving_remote_events: bool,
}

impl Session {
    /// Clears this surface's Now Playing info and removes its remote command
    /// targets. On the main thread.
    pub fn clear(&self) {
        let id = {
            let mut state = self.0.borrow_mut();
            state.metadata = None;
            state.artwork_gen = state.artwork_gen.wrapping_add(1);
            state.artwork_src = None;
            state.artwork = None;
            state.playback = MediaSessionPlaybackState::None;
            state.actions = MediaSessionActions::default();
            #[cfg(target_os = "ios")]
            deactivate_ios_session(&mut state);
            state.id
        };
        release_center_if_owner(id);
    }
}

fn release_center_if_owner(id: u64) {
    // `try_with`: also as a session drops, which may be as the thread ends
    // (a host that exits with its view in a thread local), and a panic in a
    // drop aborts. The system forgets a process's media session with it.
    let released = ACTIVE_CENTER.try_with(|c| {
        let mut c = c.borrow_mut();
        if c.owner != id {
            return false;
        }
        c.owner = 0;
        remove_targets(&mut c.targets, true);
        true
    });
    if released.unwrap_or(false) {
        clear_now_playing();
    }
}

/// Applies `command` for the engine `control` reports to. `load_artwork` loads
/// the selected artwork image, at most [`ARTWORK_PIXELS`] long, off the main
/// thread (and may invoke its callback before returning when cached). On the
/// main thread.
pub fn command(
    session: &Session,
    control: &EngineControl,
    command: &MediaSessionCommand,
    load_artwork: impl FnOnce(&ImageSource, crate::notifications::IconLoaded),
) {
    if framework_handle() == 0 {
        return;
    }
    let mut artwork_load = None;
    {
        let mut state = session.0.borrow_mut();
        match command {
            MediaSessionCommand::SetMetadata(metadata) => {
                let next_src = metadata
                    .as_ref()
                    .and_then(|meta| meta.selected_artwork(ARTWORK_PIXELS))
                    .map(|entry| entry.src.clone());
                state.metadata = metadata.clone();
                if next_src != state.artwork_src {
                    state.artwork_gen = state.artwork_gen.wrapping_add(1);
                    state.artwork_src = next_src.clone();
                    state.artwork = None;
                    if let Some(src) = next_src {
                        artwork_load = Some((state.artwork_gen, src));
                    }
                }
            }
            MediaSessionCommand::SetPlaybackState(playback) => {
                state.playback = *playback;
            }
            MediaSessionCommand::SetActions(actions) => {
                state.actions = *actions;
            }
            _ => return,
        }
    }
    let synced = Rc::new(Cell::new(false));
    if let Some((generation, src)) = artwork_load {
        let source = ImageSource {
            uri: Arc::from(src.as_str()),
            ..Default::default()
        }
        .inline();
        let weak = Rc::downgrade(&session.0);
        let control = control.clone();
        let synced_done = synced.clone();
        load_artwork(
            &source,
            Box::new(move |result| {
                let Some(shared) = weak.upgrade() else {
                    return;
                };
                let current = {
                    let mut state = shared.borrow_mut();
                    if state.artwork_gen != generation || state.artwork_src.as_deref() != Some(&src)
                    {
                        false
                    } else {
                        match result {
                            Ok(image) => {
                                state.artwork =
                                    build_artwork(&image).map(|item| CachedArtwork { item });
                            }
                            Err(error) => {
                                log::debug!("mediaSession: cannot load artwork {src}: {error}");
                                state.artwork = None;
                            }
                        }
                        true
                    }
                };
                if current {
                    synced_done.set(true);
                    sync_shared(&shared, &control);
                }
            }),
        );
    }
    if !synced.get() {
        sync_shared(&session.0, control);
    }
}

fn sync_shared(shared: &Rc<RefCell<State>>, control: &EngineControl) {
    let (id, active, metadata, artwork, playback, actions) = {
        #[cfg(target_os = "ios")]
        let mut state = shared.borrow_mut();
        #[cfg(not(target_os = "ios"))]
        let state = shared.borrow();
        let active = state.metadata.is_some()
            || state.playback != MediaSessionPlaybackState::None
            || state.actions.any();
        #[cfg(target_os = "ios")]
        if !active {
            deactivate_ios_session(&mut state);
        } else if state.playback == MediaSessionPlaybackState::Playing {
            // Only claim `AVAudioSessionCategoryPlayback` once playback
            // actually starts, so setting initial metadata or handlers never
            // interrupts another app's background audio prematurely.
            activate_ios_session(&mut state);
        }
        (
            state.id,
            active,
            state.metadata.clone(),
            state.artwork.as_ref().map(|entry| entry.item.clone()),
            state.playback,
            state.actions,
        )
    };
    if !active {
        release_center_if_owner(id);
        return;
    }

    ACTIVE_CENTER.with(|c| {
        let mut c = c.borrow_mut();
        if c.owner != id {
            remove_targets(&mut c.targets, false);
            c.owner = id;
        }
        if c.targets.is_empty() {
            install_targets(id, shared, control, &mut c.targets);
        }
    });
    update_command_enabled(actions);
    apply_now_playing(metadata.as_ref(), artwork.as_deref(), playback);
}

fn apply_now_playing(
    metadata: Option<&MediaMetadata>,
    artwork: Option<&AnyObject>,
    playback: MediaSessionPlaybackState,
) {
    let Some(cls) = AnyClass::get(c"MPNowPlayingInfoCenter") else {
        return;
    };
    // SAFETY: `MPNowPlayingInfoCenter.defaultCenter` and `setNowPlayingInfo:`
    // are documented main-thread / thread-safe APIs of MediaPlayer.
    unsafe {
        let Some(center): Option<Retained<AnyObject>> = msg_send![cls, defaultCenter] else {
            return;
        };
        if metadata.is_some() || playback != MediaSessionPlaybackState::None {
            let dict = build_now_playing_dictionary(metadata, artwork, playback);
            let _: () = msg_send![&*center, setNowPlayingInfo: Some(&*dict)];
        } else {
            let none: Option<&NSDictionary<NSString, AnyObject>> = None;
            let _: () = msg_send![&*center, setNowPlayingInfo: none];
        }
        #[cfg(target_os = "macos")]
        {
            let mp_state = macos_playback_state(playback, metadata.is_some());
            let responds: Bool =
                msg_send![&*center, respondsToSelector: objc2::sel!(setPlaybackState:)];
            if responds.as_bool() {
                let _: () = msg_send![&*center, setPlaybackState: mp_state];
            }
        }
    }
}

fn clear_now_playing() {
    let Some(cls) = AnyClass::get(c"MPNowPlayingInfoCenter") else {
        return;
    };
    // SAFETY: `MPNowPlayingInfoCenter.defaultCenter` documented API.
    unsafe {
        let Some(center): Option<Retained<AnyObject>> = msg_send![cls, defaultCenter] else {
            return;
        };
        let none: Option<&NSDictionary<NSString, AnyObject>> = None;
        let _: () = msg_send![&*center, setNowPlayingInfo: none];
        #[cfg(target_os = "macos")]
        {
            let responds: Bool =
                msg_send![&*center, respondsToSelector: objc2::sel!(setPlaybackState:)];
            if responds.as_bool() {
                let _: () = msg_send![&*center, setPlaybackState: MP_STATE_UNKNOWN];
            }
        }
    }
}

fn build_artwork(image: &CGImage) -> Option<Retained<AnyObject>> {
    let cls = AnyClass::get(c"MPMediaItemArtwork")?;
    let width = CGImage::width(Some(image)) as f64;
    let height = CGImage::height(Some(image)) as f64;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let cg: CFRetained<CGImage> = image.into();
    let bounds = CGSize::new(width, height);
    // `MPMediaItemArtwork`'s request handler may run off the main thread; build
    // the platform image wrapper on demand from the immutable `CGImage`.
    let handler = RcBlock::new(move |_requested: CGSize| -> *mut AnyObject {
        #[cfg(target_os = "macos")]
        {
            use objc2::AnyThread;
            let image = objc2_app_kit::NSImage::initWithCGImage_size(
                objc2_app_kit::NSImage::alloc(),
                &cg,
                objc2_foundation::NSSize::new(width, height),
            );
            Retained::autorelease_return(image).cast::<AnyObject>()
        }
        #[cfg(target_os = "ios")]
        {
            let image = objc2_ui_kit::UIImage::imageWithCGImage_scale_orientation(
                &cg,
                1.0,
                objc2_ui_kit::UIImageOrientation::Up,
            );
            Retained::autorelease_return(image).cast::<AnyObject>()
        }
    });
    // SAFETY: `initWithBoundsSize:requestHandler:` is available on macOS 10.12.2+
    // and iOS 10.0+; `handler` conforms to `NSImage*/UIImage* (^)(CGSize)`.
    unsafe {
        let alloc: objc2::rc::Allocated<AnyObject> = msg_send![cls, alloc];
        msg_send![alloc, initWithBoundsSize: bounds, requestHandler: &*handler]
    }
}

fn build_now_playing_dictionary(
    metadata: Option<&MediaMetadata>,
    artwork: Option<&AnyObject>,
    playback: MediaSessionPlaybackState,
) -> Retained<NSDictionary<NSString, AnyObject>> {
    let mut keys: Vec<Retained<NSString>> = Vec::with_capacity(5);
    let mut values: Vec<Retained<AnyObject>> = Vec::with_capacity(5);
    if let Some(meta) = metadata {
        keys.push(symbol_key(c"MPMediaItemPropertyTitle", "title"));
        values.push(into_any(NSString::from_str(&meta.title)));
        if let Some(artist) = &meta.artist {
            keys.push(symbol_key(c"MPMediaItemPropertyArtist", "artist"));
            values.push(into_any(NSString::from_str(artist)));
        }
        if let Some(album) = &meta.album {
            keys.push(symbol_key(c"MPMediaItemPropertyAlbumTitle", "albumTitle"));
            values.push(into_any(NSString::from_str(album)));
        }
        if let Some(artwork) = artwork {
            keys.push(symbol_key(c"MPMediaItemPropertyArtwork", "artwork"));
            // SAFETY: `artwork` is a live Objective-C object retained by the caller.
            let retained: Retained<AnyObject> =
                unsafe { Retained::retain(artwork as *const _ as *mut _) }
                    .expect("non-null artwork");
            values.push(retained);
        }
    }
    let rate = if playback == MediaSessionPlaybackState::Playing {
        1.0
    } else {
        0.0
    };
    keys.push(symbol_key(
        c"MPNowPlayingInfoPropertyPlaybackRate",
        "MPNowPlayingInfoPropertyPlaybackRate",
    ));
    values.push(into_any(NSNumber::new_f64(rate)));

    let key_refs: Vec<&NSString> = keys.iter().map(|k| &**k).collect();
    let val_refs: Vec<&AnyObject> = values.iter().map(|v| &**v).collect();
    NSDictionary::<NSString, AnyObject>::from_slices(&key_refs, &val_refs)
}

fn into_any<T: objc2::Message>(obj: Retained<T>) -> Retained<AnyObject> {
    // SAFETY: every Objective-C object is an `AnyObject`.
    unsafe { Retained::cast_unchecked(obj) }
}

#[cfg(any(target_os = "macos", test))]
const fn macos_playback_state(playback: MediaSessionPlaybackState, has_metadata: bool) -> usize {
    match playback {
        MediaSessionPlaybackState::Playing => MP_STATE_PLAYING,
        MediaSessionPlaybackState::Paused => MP_STATE_PAUSED,
        MediaSessionPlaybackState::None if has_metadata => MP_STATE_STOPPED,
        MediaSessionPlaybackState::None => MP_STATE_UNKNOWN,
        _ => MP_STATE_UNKNOWN,
    }
}

fn install_targets(
    id: u64,
    shared: &Rc<RefCell<State>>,
    control: &EngineControl,
    out: &mut Vec<CommandTarget>,
) {
    let Some(cls) = AnyClass::get(c"MPRemoteCommandCenter") else {
        return;
    };
    // SAFETY: `MPRemoteCommandCenter.sharedCommandCenter` and its command
    // properties are documented MediaPlayer APIs.
    unsafe {
        let Some(center): Option<Retained<AnyObject>> = msg_send![cls, sharedCommandCenter] else {
            return;
        };
        let play: Option<Retained<AnyObject>> = msg_send![&*center, playCommand];
        let pause: Option<Retained<AnyObject>> = msg_send![&*center, pauseCommand];
        let stop: Option<Retained<AnyObject>> = msg_send![&*center, stopCommand];
        let next: Option<Retained<AnyObject>> = msg_send![&*center, nextTrackCommand];
        let previous: Option<Retained<AnyObject>> = msg_send![&*center, previousTrackCommand];
        let toggle: Option<Retained<AnyObject>> = msg_send![&*center, togglePlayPauseCommand];

        for (cmd, action) in [
            (play, MediaSessionAction::Play),
            (pause, MediaSessionAction::Pause),
            (stop, MediaSessionAction::Stop),
            (next, MediaSessionAction::NextTrack),
            (previous, MediaSessionAction::PreviousTrack),
        ] {
            let Some(cmd) = cmd else { continue };
            let weak = Rc::downgrade(shared);
            let control = control.clone();
            let block = RcBlock::new(move |_event: *mut AnyObject| -> isize {
                if !ACTIVE_CENTER.with(|c| c.borrow().owner == id) {
                    return STATUS_FAILED;
                }
                let enabled = weak
                    .upgrade()
                    .is_some_and(|s| s.borrow().actions.get(action));
                if !enabled {
                    return STATUS_FAILED;
                }
                control.dispatch_event(ROOT_ID, EventKind::MediaSession, action.payload());
                STATUS_SUCCESS
            });
            let target: Option<Retained<AnyObject>> =
                msg_send![&*cmd, addTargetWithHandler: &*block];
            if let Some(target) = target {
                out.push(CommandTarget {
                    command: cmd,
                    target,
                });
            }
        }

        if let Some(cmd) = toggle {
            let weak = Rc::downgrade(shared);
            let control = control.clone();
            let block = RcBlock::new(move |_event: *mut AnyObject| -> isize {
                if !ACTIVE_CENTER.with(|c| c.borrow().owner == id) {
                    return STATUS_FAILED;
                }
                let chosen = weak.upgrade().and_then(|s| {
                    let s = s.borrow();
                    s.actions.toggle(s.playback)
                });
                let Some(action) = chosen else {
                    return STATUS_FAILED;
                };
                control.dispatch_event(ROOT_ID, EventKind::MediaSession, action.payload());
                STATUS_SUCCESS
            });
            let target: Option<Retained<AnyObject>> =
                msg_send![&*cmd, addTargetWithHandler: &*block];
            if let Some(target) = target {
                out.push(CommandTarget {
                    command: cmd,
                    target,
                });
            }
        }
    }
}

fn update_command_enabled(actions: MediaSessionActions) {
    let Some(cls) = AnyClass::get(c"MPRemoteCommandCenter") else {
        return;
    };
    // SAFETY: `MPRemoteCommand.setEnabled:` documented MediaPlayer API.
    unsafe {
        let Some(center): Option<Retained<AnyObject>> = msg_send![cls, sharedCommandCenter] else {
            return;
        };
        let play: Option<Retained<AnyObject>> = msg_send![&*center, playCommand];
        let pause: Option<Retained<AnyObject>> = msg_send![&*center, pauseCommand];
        let stop: Option<Retained<AnyObject>> = msg_send![&*center, stopCommand];
        let next: Option<Retained<AnyObject>> = msg_send![&*center, nextTrackCommand];
        let previous: Option<Retained<AnyObject>> = msg_send![&*center, previousTrackCommand];
        let toggle: Option<Retained<AnyObject>> = msg_send![&*center, togglePlayPauseCommand];
        for (cmd, enabled) in [
            (play, actions.play),
            (pause, actions.pause),
            (stop, actions.stop),
            (next, actions.next_track),
            (previous, actions.previous_track),
            (toggle, actions.play || actions.pause),
        ] {
            if let Some(cmd) = cmd {
                let _: () = msg_send![&*cmd, setEnabled: Bool::new(enabled)];
            }
        }
    }
}

fn remove_targets(targets: &mut Vec<CommandTarget>, disable_commands: bool) {
    for entry in targets.drain(..) {
        // SAFETY: removes only the target token returned by `addTargetWithHandler:`.
        unsafe {
            let _: () = msg_send![&*entry.command, removeTarget: Some(&*entry.target)];
            if disable_commands {
                let _: () = msg_send![&*entry.command, setEnabled: Bool::NO];
            }
        }
    }
}

/// On iOS, Control Center and lock-screen Now Playing require an active
/// playback `AVAudioSession` and remote-control event reception while playing.
#[cfg(target_os = "ios")]
fn activate_ios_session(state: &mut State) {
    let _ = load(c"/System/Library/Frameworks/AVFoundation.framework/AVFoundation");
    if !state.activated_playback_category
        && let Some(cls) = AnyClass::get(c"AVAudioSession")
    {
        // SAFETY: `AVAudioSession.sharedInstance` documented API.
        unsafe {
            let session: Retained<AnyObject> = msg_send![cls, sharedInstance];
            let current: Retained<NSString> = msg_send![&*session, category];
            if current.isEqualToString(&NSString::from_str("AVAudioSessionCategorySoloAmbient"))
                || current.isEqualToString(&NSString::from_str("AVAudioSessionCategoryAmbient"))
            {
                let playback = NSString::from_str("AVAudioSessionCategoryPlayback");
                let mut error: *mut AnyObject = std::ptr::null_mut();
                let set: Bool = msg_send![&*session, setCategory: &*playback, error: &mut error];
                if set.as_bool() {
                    let _: Bool = msg_send![&*session, setActive: Bool::YES, error: &mut error];
                    state.activated_playback_category = true;
                }
            }
        }
    }
    if !state.receiving_remote_events
        && let Some(cls) = AnyClass::get(c"UIApplication")
    {
        // SAFETY: called on the main thread inside `Mounter::apply`.
        unsafe {
            let app: Option<Retained<AnyObject>> = msg_send![cls, sharedApplication];
            if let Some(app) = app {
                let _: () = msg_send![&*app, beginReceivingRemoteControlEvents];
                state.receiving_remote_events = true;
            }
        }
    }
}

#[cfg(target_os = "ios")]
fn deactivate_ios_session(state: &mut State) {
    if state.receiving_remote_events {
        state.receiving_remote_events = false;
        if let Some(cls) = AnyClass::get(c"UIApplication") {
            // SAFETY: called on the main thread.
            unsafe {
                let app: Option<Retained<AnyObject>> = msg_send![cls, sharedApplication];
                if let Some(app) = app {
                    let _: () = msg_send![&*app, endReceivingRemoteControlEvents];
                }
            }
        }
    }
    if state.activated_playback_category {
        state.activated_playback_category = false;
        if let Some(cls) = AnyClass::get(c"AVAudioSession") {
            // SAFETY: `AVAudioSession` documented API; option `1` is
            // `AVAudioSessionSetActiveOptionNotifyOthersOnDeactivation`.
            // Restores `Ambient` (matching `audio.rs`'s idle preference) only
            // if the category is still `Playback`, leaving any category set by
            // video or speech capture in the meantime untouched.
            unsafe {
                let session: Retained<AnyObject> = msg_send![cls, sharedInstance];
                let current: Retained<NSString> = msg_send![&*session, category];
                if current.isEqualToString(&NSString::from_str("AVAudioSessionCategoryPlayback")) {
                    let mut error: *mut AnyObject = std::ptr::null_mut();
                    let _: Bool = msg_send![
                        &*session,
                        setActive: Bool::NO,
                        withOptions: 1usize,
                        error: &mut error
                    ];
                    let ambient = NSString::from_str("AVAudioSessionCategoryAmbient");
                    let _: Bool = msg_send![&*session, setCategory: &*ambient, error: &mut error];
                }
            }
        }
    }
}

fn symbol_key(symbol: &CStr, fallback: &str) -> Retained<NSString> {
    let handle = framework_handle();
    if handle != 0 {
        // SAFETY: `symbol` is NUL-terminated; exported MediaPlayer property
        // keys are `NSString * const` globals.
        unsafe {
            let slot =
                libc::dlsym(handle as *mut c_void, symbol.as_ptr()).cast::<*const NSString>();
            if !slot.is_null() && !(*slot).is_null() {
                return NSString::from_str(&(**slot).to_string());
            }
        }
    }
    NSString::from_str(fallback)
}

fn framework_handle() -> usize {
    static HANDLE: OnceLock<usize> = OnceLock::new();
    *HANDLE.get_or_init(|| load(c"/System/Library/Frameworks/MediaPlayer.framework/MediaPlayer"))
}

fn load(framework: &CStr) -> usize {
    // SAFETY: loads a system framework; the handle is kept for the process.
    let handle = unsafe { libc::dlopen(framework.as_ptr(), libc::RTLD_LAZY) };
    if handle.is_null() {
        log::error!("cannot load {}", framework.to_string_lossy());
        0
    } else {
        handle as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_play_pause_chooses_action_from_playback_state_and_handlers() {
        let both = MediaSessionActions::new(true, true, false);
        assert_eq!(
            both.toggle(MediaSessionPlaybackState::Playing),
            Some(MediaSessionAction::Pause)
        );
        assert_eq!(
            both.toggle(MediaSessionPlaybackState::Paused),
            Some(MediaSessionAction::Play)
        );
        assert_eq!(
            both.toggle(MediaSessionPlaybackState::None),
            Some(MediaSessionAction::Play)
        );

        let play_only = MediaSessionActions::new(true, false, false);
        assert_eq!(
            play_only.toggle(MediaSessionPlaybackState::Playing),
            Some(MediaSessionAction::Play)
        );

        let pause_only = MediaSessionActions::new(false, true, false);
        assert_eq!(
            pause_only.toggle(MediaSessionPlaybackState::Paused),
            Some(MediaSessionAction::Pause)
        );

        let stop_only = MediaSessionActions::new(false, false, true);
        assert_eq!(stop_only.toggle(MediaSessionPlaybackState::Playing), None);
    }

    #[test]
    fn track_commands_follow_the_enabled_actions() {
        assert_ne!(framework_handle(), 0);
        let cls = AnyClass::get(c"MPRemoteCommandCenter").unwrap();
        // SAFETY: the same MediaPlayer command properties as update_command_enabled.
        unsafe {
            let center: Retained<AnyObject> = msg_send![cls, sharedCommandCenter];
            let next: Retained<AnyObject> = msg_send![&*center, nextTrackCommand];
            let previous: Retained<AnyObject> = msg_send![&*center, previousTrackCommand];
            for (can_next, can_previous) in [(true, false), (false, true), (false, false)] {
                let mut actions = MediaSessionActions::default();
                actions.set(MediaSessionAction::NextTrack, can_next);
                actions.set(MediaSessionAction::PreviousTrack, can_previous);
                update_command_enabled(actions);
                let n: Bool = msg_send![&*next, isEnabled];
                let p: Bool = msg_send![&*previous, isEnabled];
                assert_eq!((n.as_bool(), p.as_bool()), (can_next, can_previous));
            }
        }
    }

    #[test]
    fn macos_playback_state_mapping() {
        assert_eq!(
            macos_playback_state(MediaSessionPlaybackState::Playing, false),
            MP_STATE_PLAYING
        );
        assert_eq!(
            macos_playback_state(MediaSessionPlaybackState::Paused, true),
            MP_STATE_PAUSED
        );
        assert_eq!(
            macos_playback_state(MediaSessionPlaybackState::None, true),
            MP_STATE_STOPPED
        );
        assert_eq!(
            macos_playback_state(MediaSessionPlaybackState::None, false),
            MP_STATE_UNKNOWN
        );
    }

    #[test]
    fn now_playing_dictionary_populates_media_player_keys_and_rate() {
        assert_ne!(framework_handle(), 0, "MediaPlayer.framework loads");
        let meta = MediaMetadata::new("Dawn").artist("Helios");
        let dict =
            build_now_playing_dictionary(Some(&meta), None, MediaSessionPlaybackState::Playing);
        assert_eq!(dict.count(), 3);

        let title_key = symbol_key(c"MPMediaItemPropertyTitle", "title");
        let artist_key = symbol_key(c"MPMediaItemPropertyArtist", "artist");
        let album_key = symbol_key(c"MPMediaItemPropertyAlbumTitle", "albumTitle");
        let artwork_key = symbol_key(c"MPMediaItemPropertyArtwork", "artwork");
        let rate_key = symbol_key(
            c"MPNowPlayingInfoPropertyPlaybackRate",
            "MPNowPlayingInfoPropertyPlaybackRate",
        );

        let title = dict
            .objectForKey(&title_key)
            .and_then(|v| v.downcast::<NSString>().ok())
            .map(|s| s.to_string());
        let artist = dict
            .objectForKey(&artist_key)
            .and_then(|v| v.downcast::<NSString>().ok())
            .map(|s| s.to_string());
        let rate = dict
            .objectForKey(&rate_key)
            .and_then(|v| v.downcast::<NSNumber>().ok())
            .map(|n| n.as_f64());
        assert_eq!(title.as_deref(), Some("Dawn"));
        assert_eq!(artist.as_deref(), Some("Helios"));
        assert!(dict.objectForKey(&album_key).is_none());
        assert!(dict.objectForKey(&artwork_key).is_none());
        assert_eq!(rate, Some(1.0));

        // Build a real 2x2 CGImage and confirm `MPMediaItemPropertyArtwork` is populated.
        let rgba = [255u8; 2 * 2 * 4];
        let color_space = objc2_core_graphics::CGColorSpace::new_device_rgb().unwrap();
        let data = objc2_core_foundation::CFData::from_bytes(&rgba);
        let provider = objc2_core_graphics::CGDataProvider::with_cf_data(Some(&data)).unwrap();
        // SAFETY: `rgba` is 2x2 RGBA8 (4 bytes/pixel, 8 bytes/row, premultiplied last).
        let cg = unsafe {
            CGImage::new(
                2,
                2,
                8,
                32,
                8,
                Some(&color_space),
                objc2_core_graphics::CGBitmapInfo(
                    objc2_core_graphics::CGImageAlphaInfo::PremultipliedLast.0,
                ),
                Some(&provider),
                std::ptr::null(),
                false,
                objc2_core_graphics::CGColorRenderingIntent::RenderingIntentDefault,
            )
        }
        .expect("2x2 CGImage");
        let artwork = build_artwork(&cg).expect("MPMediaItemArtwork");
        let with_art = build_now_playing_dictionary(
            Some(&meta),
            Some(&artwork),
            MediaSessionPlaybackState::Playing,
        );
        assert_eq!(with_art.count(), 4);
        assert!(with_art.objectForKey(&artwork_key).is_some());
    }
}
