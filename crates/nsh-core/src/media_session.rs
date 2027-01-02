//! System media controls (`nsh`'s `MediaSession`): Now Playing / Control
//! Center and `MPRemoteCommandCenter` on iOS and macOS, `MediaSession` and a
//! `MediaStyle` notification on Android, SMTC on Windows, MPRIS over D-Bus on
//! Linux, and `navigator.mediaSession` on the web.
//!
//! The core sends [`Command::MediaSession`](crate::Command::MediaSession) on
//! [`ROOT_ID`](crate::ROOT_ID) where
//! [`Environment::media_session`](crate::platform::Environment::media_session)
//! holds and [`Access::allows_media_session`](crate::access::Access::allows_media_session)
//! grants it; the platform reports transport presses back as the root's
//! [`EventKind::MediaSession`](crate::EventKind::MediaSession).

use std::sync::{Arc, Mutex};

use crate::{
    EventPayload, PayloadValue,
    element::{JsObject, PropEnum},
};

/// The payload key of [`EventKind::MediaSession`](crate::EventKind::MediaSession):
/// the [`MediaSessionAction::as_str`] name of the control pressed.
pub const ACTION: &str = "action";
/// The payload key carrying the target time in seconds for
/// [`MediaSessionAction::SeekTo`].
pub const SEEK_TIME: &str = "seekTime";
/// The payload key carrying the relative offset in seconds for
/// [`MediaSessionAction::SeekBackward`] and
/// [`MediaSessionAction::SeekForward`].
pub const SEEK_OFFSET: &str = "seekOffset";
/// The payload key indicating whether a seek is a live scrub preview rather
/// than a final commit.
pub const FAST_SEEK: &str = "fastSeek";

/// Where playback stands on the timeline (`nsh`'s
/// `MediaSession.setPositionState`,
/// [`set_media_position_state`](crate::prelude::set_media_position_state)).
///
/// Times are in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct MediaPositionState {
    /// Total media duration in seconds (`>= 0`, finite).
    pub duration: f64,
    /// Playback speed multiplier (finite and non-zero; defaults to `1.0`).
    pub playback_rate: f64,
    /// Elapsed playback position in seconds (`0.0 <= position <= duration`,
    /// finite; defaults to `0.0`).
    pub position: f64,
}

impl MediaPositionState {
    /// Position state with `duration` seconds, `playback_rate = 1.0`, and
    /// `position = 0.0`.
    pub fn new(duration: f64) -> Self {
        Self {
            duration,
            playback_rate: 1.0,
            position: 0.0,
        }
    }

    /// Validates `duration`, `playback_rate`, and `position` against W3C
    /// `MediaSession.setPositionState` bounds.
    pub fn try_new(duration: f64, playback_rate: f64, position: f64) -> Result<Self, &'static str> {
        Self {
            duration,
            playback_rate,
            position,
        }
        .validate()
    }

    /// Sets the playback speed multiplier.
    pub fn playback_rate(mut self, playback_rate: f64) -> Self {
        self.playback_rate = playback_rate;
        self
    }

    /// Sets the elapsed playback position in seconds.
    pub fn position(mut self, position: f64) -> Self {
        self.position = position;
        self
    }

    /// Checks that all fields are finite, `duration >= 0`, `playback_rate != 0`,
    /// and `0 <= position <= duration`, normalizing `-0.0` to `0.0`.
    pub fn validate(self) -> Result<Self, &'static str> {
        if !self.duration.is_finite() || self.duration < 0.0 {
            return Err("duration must be a finite non-negative number");
        }
        if !self.playback_rate.is_finite() || self.playback_rate == 0.0 {
            return Err("playbackRate must be a finite non-zero number");
        }
        if !self.position.is_finite() || self.position < 0.0 || self.position > self.duration {
            return Err("position must be a finite number between 0 and duration");
        }
        Ok(Self {
            duration: if self.duration == 0.0 {
                0.0
            } else {
                self.duration
            },
            playback_rate: self.playback_rate,
            position: if self.position == 0.0 {
                0.0
            } else {
                self.position
            },
        })
    }
}

/// Optional parameters delivered with a [`MediaSessionAction`]
/// (`nsh`'s `MediaSession.setActionHandler`,
/// [`set_media_action_handler_with`](crate::prelude::set_media_action_handler_with)).
#[derive(Debug, Clone, Copy, Default, PartialEq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct MediaSessionActionDetails {
    /// Target playback time in seconds (set for [`MediaSessionAction::SeekTo`]).
    #[prop(rename = "seekTime", skip_none)]
    pub seek_time: Option<f64>,
    /// Relative skip distance in seconds (set for
    /// [`MediaSessionAction::SeekBackward`] and
    /// [`MediaSessionAction::SeekForward`]).
    #[prop(rename = "seekOffset", skip_none)]
    pub seek_offset: Option<f64>,
    /// Whether the user is still scrubbing rather than committing a final seek.
    #[prop(rename = "fastSeek", skip_none)]
    pub fast_seek: Option<bool>,
}

impl MediaSessionActionDetails {
    /// Details for an absolute seek to `seek_time` seconds.
    pub fn seek_to(seek_time: f64) -> Self {
        Self {
            seek_time: Some(seek_time),
            seek_offset: None,
            fast_seek: None,
        }
    }

    /// Details for a relative seek by `seek_offset` seconds.
    pub fn seek_offset(seek_offset: f64) -> Self {
        Self {
            seek_time: None,
            seek_offset: Some(seek_offset),
            fast_seek: None,
        }
    }

    /// Marks whether this seek is a live scrub preview (`fastSeek`).
    pub fn fast_seek(mut self, fast_seek: bool) -> Self {
        self.fast_seek = Some(fast_seek);
        self
    }

    /// Whether no detail fields are set.
    pub const fn is_empty(&self) -> bool {
        self.seek_time.is_none() && self.seek_offset.is_none() && self.fast_seek.is_none()
    }
}

/// What the app plays (`nsh`'s `MediaSession.metadata`,
/// [`set_media_metadata`](crate::prelude::set_media_metadata)).
#[derive(Debug, Clone, Default, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct MediaMetadata {
    /// Its title.
    pub title: String,
    /// Its artist.
    #[prop(skip_none)]
    pub artist: Option<String>,
    /// Its album.
    #[prop(skip_none)]
    pub album: Option<String>,
}

impl MediaMetadata {
    /// Track metadata with `title` and no artist or album.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            artist: None,
            album: None,
        }
    }

    /// Sets the track's artist.
    pub fn artist(mut self, artist: impl Into<String>) -> Self {
        self.artist = Some(artist.into());
        self
    }

    /// Sets the track's album.
    pub fn album(mut self, album: impl Into<String>) -> Self {
        self.album = Some(album.into());
        self
    }
}

/// How the app's playback stands (`nsh`'s `MediaSession.playbackState`,
/// [`set_media_playback_state`](crate::prelude::set_media_playback_state)).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PropEnum)]
#[non_exhaustive]
pub enum MediaSessionPlaybackState {
    /// Nothing plays or is paused.
    #[default]
    None,
    /// Media is playing.
    Playing,
    /// Media is paused.
    Paused,
}

impl MediaSessionPlaybackState {
    /// Its JS name (`"none"`, `"playing"`, `"paused"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Playing => "playing",
            Self::Paused => "paused",
        }
    }

    /// Parses a [`Self::as_str`] name.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "none" => Self::None,
            "playing" => Self::Playing,
            "paused" => Self::Paused,
            _ => return None,
        })
    }
}

/// A transport control the user pressed in the system's media controls
/// (`nsh`'s `MediaSession.setActionHandler`,
/// [`set_media_action_handler`](crate::prelude::set_media_action_handler)).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PropEnum)]
#[non_exhaustive]
pub enum MediaSessionAction {
    /// Start or resume playback.
    #[default]
    Play,
    /// Pause playback.
    Pause,
    /// Stop playback.
    Stop,
    /// Go to the next track.
    #[prop(rename = "nexttrack")]
    NextTrack,
    /// Go to the previous track.
    #[prop(rename = "previoustrack")]
    PreviousTrack,
    /// Seek to an absolute playback time in seconds.
    #[prop(rename = "seekto")]
    SeekTo,
    /// Seek backward by a relative offset in seconds.
    #[prop(rename = "seekbackward")]
    SeekBackward,
    /// Seek forward by a relative offset in seconds.
    #[prop(rename = "seekforward")]
    SeekForward,
}

impl MediaSessionAction {
    /// Every supported transport action, in index order.
    pub const ALL: &[Self] = &[
        Self::Play,
        Self::Pause,
        Self::Stop,
        Self::NextTrack,
        Self::PreviousTrack,
        Self::SeekTo,
        Self::SeekBackward,
        Self::SeekForward,
    ];

    /// Its JS and protocol name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Play => "play",
            Self::Pause => "pause",
            Self::Stop => "stop",
            Self::NextTrack => "nexttrack",
            Self::PreviousTrack => "previoustrack",
            Self::SeekTo => "seekto",
            Self::SeekBackward => "seekbackward",
            Self::SeekForward => "seekforward",
        }
    }

    /// Parses a [`Self::as_str`] name.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "play" => Self::Play,
            "pause" => Self::Pause,
            "stop" => Self::Stop,
            "nexttrack" => Self::NextTrack,
            "previoustrack" => Self::PreviousTrack,
            "seekto" => Self::SeekTo,
            "seekbackward" => Self::SeekBackward,
            "seekforward" => Self::SeekForward,
            _ => return None,
        })
    }

    /// Whether this action is a seeking control carrying
    /// [`MediaSessionActionDetails`].
    pub const fn is_seek(self) -> bool {
        matches!(self, Self::SeekTo | Self::SeekBackward | Self::SeekForward)
    }

    /// Slot index in [`Self::ALL`].
    pub(crate) const fn index(self) -> usize {
        match self {
            Self::Play => 0,
            Self::Pause => 1,
            Self::Stop => 2,
            Self::NextTrack => 3,
            Self::PreviousTrack => 4,
            Self::SeekTo => 5,
            Self::SeekBackward => 6,
            Self::SeekForward => 7,
        }
    }

    /// The [`EventKind::MediaSession`](crate::EventKind::MediaSession) payload
    /// reporting this action.
    pub fn payload(self) -> EventPayload {
        EventPayload::Map(vec![(ACTION, PayloadValue::Str(self.as_str().to_owned()))])
    }

    /// The [`EventKind::MediaSession`](crate::EventKind::MediaSession) payload
    /// reporting this action together with seek `details`.
    pub fn payload_with(self, details: &MediaSessionActionDetails) -> EventPayload {
        let mut entries = vec![(ACTION, PayloadValue::Str(self.as_str().to_owned()))];
        if let Some(seek_time) = details.seek_time
            && seek_time.is_finite()
            && seek_time >= 0.0
        {
            entries.push((SEEK_TIME, PayloadValue::Number(seek_time)));
        }
        if let Some(seek_offset) = details.seek_offset
            && seek_offset.is_finite()
            && seek_offset >= 0.0
        {
            entries.push((SEEK_OFFSET, PayloadValue::Number(seek_offset)));
        }
        if let Some(fast_seek) = details.fast_seek {
            entries.push((FAST_SEEK, PayloadValue::Bool(fast_seek)));
        }
        EventPayload::Map(entries)
    }

    /// Reads the action from an [`EventKind::MediaSession`](crate::EventKind::MediaSession)
    /// payload.
    pub fn from_payload(payload: &EventPayload) -> Option<Self> {
        let EventPayload::Map(entries) = payload else {
            return None;
        };
        entries.iter().find_map(|(k, v)| match v {
            PayloadValue::Str(name) if *k == ACTION => Self::from_name(name),
            _ => None,
        })
    }

    /// Reads the action and any seek details from an
    /// [`EventKind::MediaSession`](crate::EventKind::MediaSession) payload.
    pub fn from_payload_with(payload: &EventPayload) -> Option<(Self, MediaSessionActionDetails)> {
        let EventPayload::Map(entries) = payload else {
            return None;
        };
        let mut action = None;
        let mut details = MediaSessionActionDetails::default();
        for (k, v) in entries {
            match (*k, v) {
                (ACTION, PayloadValue::Str(name)) => action = Self::from_name(name),
                (SEEK_TIME, PayloadValue::Number(t)) if t.is_finite() && *t >= 0.0 => {
                    details.seek_time = Some(*t);
                }
                (SEEK_OFFSET, PayloadValue::Number(o)) if o.is_finite() && *o >= 0.0 => {
                    details.seek_offset = Some(*o);
                }
                (FAST_SEEK, PayloadValue::Bool(fast)) => {
                    details.fast_seek = Some(*fast);
                }
                _ => {}
            }
        }
        action.map(|a| (a, details))
    }
}

/// Which transport actions the app handles ([`MediaSessionCommand::SetActions`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct MediaSessionActions {
    /// [`MediaSessionAction::Play`] has a handler.
    pub play: bool,
    /// [`MediaSessionAction::Pause`] has a handler.
    pub pause: bool,
    /// [`MediaSessionAction::Stop`] has a handler.
    pub stop: bool,
    /// [`MediaSessionAction::NextTrack`] has a handler.
    pub next_track: bool,
    /// [`MediaSessionAction::PreviousTrack`] has a handler.
    pub previous_track: bool,
    /// [`MediaSessionAction::SeekTo`] has a handler.
    pub seek_to: bool,
    /// [`MediaSessionAction::SeekBackward`] has a handler.
    pub seek_backward: bool,
    /// [`MediaSessionAction::SeekForward`] has a handler.
    pub seek_forward: bool,
}

impl MediaSessionActions {
    /// Creates a mask for `play`, `pause` and `stop`. Enable track and seek actions with [`Self::set`].
    pub const fn new(play: bool, pause: bool, stop: bool) -> Self {
        Self {
            play,
            pause,
            stop,
            next_track: false,
            previous_track: false,
            seek_to: false,
            seek_backward: false,
            seek_forward: false,
        }
    }

    /// Whether at least one transport action has a handler.
    pub const fn any(self) -> bool {
        self.play
            || self.pause
            || self.stop
            || self.next_track
            || self.previous_track
            || self.seek_to
            || self.seek_backward
            || self.seek_forward
    }

    /// Whether `action` has a handler.
    pub const fn get(self, action: MediaSessionAction) -> bool {
        match action {
            MediaSessionAction::Play => self.play,
            MediaSessionAction::Pause => self.pause,
            MediaSessionAction::Stop => self.stop,
            MediaSessionAction::NextTrack => self.next_track,
            MediaSessionAction::PreviousTrack => self.previous_track,
            MediaSessionAction::SeekTo => self.seek_to,
            MediaSessionAction::SeekBackward => self.seek_backward,
            MediaSessionAction::SeekForward => self.seek_forward,
        }
    }

    /// Marks `action` as handled (`true`) or cleared (`false`).
    pub fn set(&mut self, action: MediaSessionAction, enabled: bool) {
        match action {
            MediaSessionAction::Play => self.play = enabled,
            MediaSessionAction::Pause => self.pause = enabled,
            MediaSessionAction::Stop => self.stop = enabled,
            MediaSessionAction::NextTrack => self.next_track = enabled,
            MediaSessionAction::PreviousTrack => self.previous_track = enabled,
            MediaSessionAction::SeekTo => self.seek_to = enabled,
            MediaSessionAction::SeekBackward => self.seek_backward = enabled,
            MediaSessionAction::SeekForward => self.seek_forward = enabled,
        }
    }

    /// Chooses the [`MediaSessionAction`] for a combined play/pause transport
    /// key (headset single-press, Apple `togglePlayPauseCommand`, MPRIS
    /// `PlayPause`).
    pub const fn toggle(self, playback: MediaSessionPlaybackState) -> Option<MediaSessionAction> {
        if matches!(playback, MediaSessionPlaybackState::Playing) && self.pause {
            Some(MediaSessionAction::Pause)
        } else if self.play {
            Some(MediaSessionAction::Play)
        } else if self.pause {
            Some(MediaSessionAction::Pause)
        } else {
            None
        }
    }
}

/// What the core asks the platform's media session to show or listen to
/// ([`crate::Command::MediaSession`], on [`crate::ROOT_ID`]).
///
/// Sent only where [`Environment::media_session`](crate::platform::Environment::media_session)
/// holds and [`Access::allows_media_session`](crate::access::Access::allows_media_session)
/// grants it.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum MediaSessionCommand {
    /// Sets or clears (`None`) the track metadata.
    SetMetadata(Option<MediaMetadata>),
    /// Sets the playback state.
    SetPlaybackState(MediaSessionPlaybackState),
    /// Sets or clears (`None`) the timeline position state.
    SetPositionState(Option<MediaPositionState>),
    /// Updates which transport actions have handlers.
    SetActions(MediaSessionActions),
}

impl Default for MediaSessionCommand {
    fn default() -> Self {
        Self::SetPlaybackState(MediaSessionPlaybackState::None)
    }
}

/// The engine's shared media session snapshot, read synchronously by
/// `MediaSession.metadata` / `MediaSession.playbackState` in JS and
/// [`media_metadata`](crate::prelude::media_metadata) /
/// [`media_playback_state`](crate::prelude::media_playback_state) /
/// [`media_position_state`](crate::prelude::media_position_state) in Rust.
#[doc(hidden)]
#[derive(Debug, Clone, Default)]
pub struct MediaSessionCell(Arc<Mutex<MediaSessionSnapshot>>);

#[derive(Debug, Default)]
struct MediaSessionSnapshot {
    metadata: Option<MediaMetadata>,
    playback_state: MediaSessionPlaybackState,
    position_state: Option<MediaPositionState>,
}

/// Type-erased callback registered for a [`MediaSessionAction`].
pub(crate) type MediaActionHandler = std::rc::Rc<dyn Fn(&MediaSessionActionDetails)>;

impl MediaSessionCell {
    pub(crate) fn metadata(&self) -> Option<MediaMetadata> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .metadata
            .clone()
    }

    pub(crate) fn set_metadata(&self, metadata: Option<MediaMetadata>) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).metadata = metadata;
    }

    pub(crate) fn playback_state(&self) -> MediaSessionPlaybackState {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .playback_state
    }

    pub(crate) fn set_playback_state(&self, state: MediaSessionPlaybackState) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .playback_state = state;
    }

    pub(crate) fn position_state(&self) -> Option<MediaPositionState> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .position_state
    }

    pub(crate) fn set_position_state(&self, state: Option<MediaPositionState>) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .position_state = state;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_builders_and_defaults() {
        let empty = MediaMetadata::default();
        assert_eq!(empty.title, "");
        assert_eq!(empty.artist, None);
        assert_eq!(empty.album, None);

        let track = MediaMetadata::new("Midnight Drive")
            .artist("Aurora")
            .album("Skylines");
        assert_eq!(track.title, "Midnight Drive");
        assert_eq!(track.artist.as_deref(), Some("Aurora"));
        assert_eq!(track.album.as_deref(), Some("Skylines"));
    }

    #[test]
    fn playback_states_and_actions_round_trip() {
        for state in [
            MediaSessionPlaybackState::None,
            MediaSessionPlaybackState::Playing,
            MediaSessionPlaybackState::Paused,
        ] {
            assert_eq!(
                MediaSessionPlaybackState::from_name(state.as_str()),
                Some(state)
            );
        }
        assert_eq!(MediaSessionPlaybackState::from_name("stopped"), None);

        let mut mask = MediaSessionActions::default();
        assert!(!mask.any());
        for (index, &action) in MediaSessionAction::ALL.iter().enumerate() {
            assert_eq!(action.index(), index);
            assert_eq!(MediaSessionAction::from_name(action.as_str()), Some(action));
            assert_eq!(
                MediaSessionAction::from_payload(&action.payload()),
                Some(action)
            );
            mask.set(action, true);
            assert!(mask.get(action));
            assert!(mask.any());
            mask.set(action, false);
            assert!(!mask.any());
        }
        assert_eq!(MediaSessionAction::from_name("skipad"), None);
        assert_eq!(MediaSessionAction::from_payload(&EventPayload::None), None);

        let seek_details = MediaSessionActionDetails::seek_to(42.5).fast_seek(true);
        let seek_payload = MediaSessionAction::SeekTo.payload_with(&seek_details);
        assert_eq!(
            MediaSessionAction::from_payload(&seek_payload),
            Some(MediaSessionAction::SeekTo)
        );
        assert_eq!(
            MediaSessionAction::from_payload_with(&seek_payload),
            Some((MediaSessionAction::SeekTo, seek_details))
        );
        let skip_details = MediaSessionActionDetails::seek_offset(10.0);
        let skip_payload = MediaSessionAction::SeekForward.payload_with(&skip_details);
        assert_eq!(
            MediaSessionAction::from_payload_with(&skip_payload),
            Some((MediaSessionAction::SeekForward, skip_details))
        );
        assert_eq!(
            MediaPositionState::try_new(180.0, 1.5, 42.0),
            Ok(MediaPositionState {
                duration: 180.0,
                playback_rate: 1.5,
                position: 42.0,
            })
        );
        assert!(MediaPositionState::try_new(-1.0, 1.0, 0.0).is_err());
        assert!(MediaPositionState::try_new(10.0, 0.0, 0.0).is_err());
        assert!(MediaPositionState::try_new(10.0, 1.0, 11.0).is_err());
        assert!(MediaPositionState::try_new(f64::NAN, 1.0, 0.0).is_err());
        assert!(MediaPositionState::try_new(10.0, f64::INFINITY, 0.0).is_err());
        assert!(MediaPositionState::try_new(10.0, 1.0, -0.5).is_err());
        assert_eq!(
            MediaPositionState::try_new(-0.0, 1.0, -0.0)
                .map(|s| (s.duration.is_sign_positive(), s.position.is_sign_positive())),
            Ok((true, true))
        );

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
        assert_eq!(
            MediaSessionActions::new(true, false, false).toggle(MediaSessionPlaybackState::Playing),
            Some(MediaSessionAction::Play)
        );
        assert_eq!(
            MediaSessionActions::new(false, true, false).toggle(MediaSessionPlaybackState::Paused),
            Some(MediaSessionAction::Pause)
        );
        assert_eq!(
            MediaSessionActions::new(false, false, true).toggle(MediaSessionPlaybackState::Playing),
            None
        );
    }
}
