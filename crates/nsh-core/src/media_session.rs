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

/// One artwork image in [`MediaMetadata::artwork`] (`nsh`'s
/// `MediaMetadata.artwork`, W3C's `MediaImage`).
#[derive(Debug, Clone, Default, PartialEq, Eq, JsObject)]
#[prop(exact)]
#[non_exhaustive]
pub struct MediaArtwork {
    /// Its URL or URI (`https://…`, `file://…`, `asset:/…`, `data:…`, or a
    /// relative URL on the web).
    pub src: String,
    /// Its dimensions, space-separated (for example `"512x512"` or
    /// `"96x96 128x128"`).
    #[prop(skip_none)]
    pub sizes: Option<String>,
    /// Its MIME type (for example `"image/png"`).
    #[prop(skip_none, rename = "type")]
    pub mime_type: Option<String>,
}

impl MediaArtwork {
    /// Artwork referencing `src` with no declared sizes or MIME type.
    pub fn new(src: impl Into<String>) -> Self {
        Self {
            src: src.into(),
            sizes: None,
            mime_type: None,
        }
    }

    /// Sets the declared image sizes (for example `"512x512"`).
    pub fn sizes(mut self, sizes: impl Into<String>) -> Self {
        self.sizes = Some(sizes.into());
        self
    }

    /// Sets the declared MIME type (for example `"image/png"`).
    pub fn mime_type(mut self, mime_type: impl Into<String>) -> Self {
        self.mime_type = Some(mime_type.into());
        self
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
    /// Its artwork candidates, matching W3C's `MediaMetadata.artwork`.
    #[prop(skip_none)]
    pub artwork: Option<Vec<MediaArtwork>>,
}

impl MediaMetadata {
    /// Track metadata with `title` and no artist, album, or artwork.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            artist: None,
            album: None,
            artwork: None,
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

    /// Sets the track's artwork candidates.
    pub fn artwork(mut self, artwork: impl IntoIterator<Item = MediaArtwork>) -> Self {
        self.artwork = Some(artwork.into_iter().collect());
        self
    }

    /// Picks the best artwork candidate for a `target_px` square slot.
    pub fn selected_artwork(&self, target_px: u32) -> Option<&MediaArtwork> {
        select_artwork(self.artwork.as_deref().unwrap_or(&[]), target_px)
    }
}

/// Picks the best non-empty artwork candidate for a `target_px` square slot.
///
/// Prefers the smallest concrete size `>= target_px`, then `"any"`, then the
/// largest concrete size `< target_px`, and finally the first unsized entry.
pub fn select_artwork(entries: &[MediaArtwork], target_px: u32) -> Option<&MediaArtwork> {
    select_artwork_where(entries, target_px, |_| true)
}

/// Like [`select_artwork`], considering only entries accepted by `allow`.
pub fn select_artwork_where(
    entries: &[MediaArtwork],
    target_px: u32,
    mut allow: impl FnMut(&MediaArtwork) -> bool,
) -> Option<&MediaArtwork> {
    let mut best_covering: Option<(u32, &MediaArtwork)> = None;
    let mut best_any: Option<&MediaArtwork> = None;
    let mut best_smaller: Option<(u32, &MediaArtwork)> = None;
    let mut first_unsized: Option<&MediaArtwork> = None;

    for entry in entries {
        if entry.src.trim().is_empty() || !allow(entry) {
            continue;
        }
        let mut saw_size = false;
        if let Some(sizes) = entry.sizes.as_deref() {
            for token in sizes.split_whitespace() {
                if token.eq_ignore_ascii_case("any") {
                    saw_size = true;
                    if best_any.is_none() {
                        best_any = Some(entry);
                    }
                    continue;
                }
                if let Some((w, h)) = token.split_once(['x', 'X'])
                    && let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.parse::<u32>())
                    && w > 0
                    && h > 0
                {
                    saw_size = true;
                    let side = w.max(h);
                    if side >= target_px {
                        if best_covering.is_none_or(|(cur, _)| side < cur) {
                            best_covering = Some((side, entry));
                        }
                    } else if best_smaller.is_none_or(|(cur, _)| side > cur) {
                        best_smaller = Some((side, entry));
                    }
                }
            }
        }
        if !saw_size && first_unsized.is_none() {
            first_unsized = Some(entry);
        }
    }

    best_covering
        .map(|(_, entry)| entry)
        .or(best_any)
        .or_else(|| best_smaller.map(|(_, entry)| entry))
        .or(first_unsized)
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
}

impl MediaSessionAction {
    /// Every supported transport action, in index order.
    pub const ALL: &[Self] = &[
        Self::Play,
        Self::Pause,
        Self::Stop,
        Self::NextTrack,
        Self::PreviousTrack,
    ];

    /// Its JS and protocol name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Play => "play",
            Self::Pause => "pause",
            Self::Stop => "stop",
            Self::NextTrack => "nexttrack",
            Self::PreviousTrack => "previoustrack",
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
            _ => return None,
        })
    }

    /// Slot index in [`Self::ALL`].
    pub(crate) const fn index(self) -> usize {
        match self {
            Self::Play => 0,
            Self::Pause => 1,
            Self::Stop => 2,
            Self::NextTrack => 3,
            Self::PreviousTrack => 4,
        }
    }

    /// The [`EventKind::MediaSession`](crate::EventKind::MediaSession) payload
    /// reporting this action.
    pub fn payload(self) -> EventPayload {
        EventPayload::Map(vec![(ACTION, PayloadValue::Str(self.as_str().to_owned()))])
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
}

impl MediaSessionActions {
    /// Creates a mask for `play`, `pause` and `stop`. Enable track actions with [`Self::set`].
    pub const fn new(play: bool, pause: bool, stop: bool) -> Self {
        Self {
            play,
            pause,
            stop,
            next_track: false,
            previous_track: false,
        }
    }

    /// Whether at least one transport action has a handler.
    pub const fn any(self) -> bool {
        self.play || self.pause || self.stop || self.next_track || self.previous_track
    }

    /// Whether `action` has a handler.
    pub const fn get(self, action: MediaSessionAction) -> bool {
        match action {
            MediaSessionAction::Play => self.play,
            MediaSessionAction::Pause => self.pause,
            MediaSessionAction::Stop => self.stop,
            MediaSessionAction::NextTrack => self.next_track,
            MediaSessionAction::PreviousTrack => self.previous_track,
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
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MediaSessionCommand {
    /// Sets or clears (`None`) the track metadata.
    SetMetadata(Option<MediaMetadata>),
    /// Sets the playback state.
    SetPlaybackState(MediaSessionPlaybackState),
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
/// [`media_playback_state`](crate::prelude::media_playback_state) in Rust.
#[doc(hidden)]
#[derive(Debug, Clone, Default)]
pub struct MediaSessionCell(Arc<Mutex<(Option<MediaMetadata>, MediaSessionPlaybackState)>>);

impl MediaSessionCell {
    pub(crate) fn metadata(&self) -> Option<MediaMetadata> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).0.clone()
    }

    pub(crate) fn set_metadata(&self, metadata: Option<MediaMetadata>) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).0 = metadata;
    }

    pub(crate) fn playback_state(&self) -> MediaSessionPlaybackState {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).1
    }

    pub(crate) fn set_playback_state(&self, state: MediaSessionPlaybackState) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).1 = state;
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
        assert_eq!(empty.artwork, None);

        let art = MediaArtwork::new("https://example.com/cover.png")
            .sizes("512x512")
            .mime_type("image/png");
        let track = MediaMetadata::new("Midnight Drive")
            .artist("Aurora")
            .album("Skylines")
            .artwork([art.clone()]);
        assert_eq!(track.title, "Midnight Drive");
        assert_eq!(track.artist.as_deref(), Some("Aurora"));
        assert_eq!(track.album.as_deref(), Some("Skylines"));
        assert_eq!(track.artwork.as_deref(), Some(std::slice::from_ref(&art)));
    }

    #[test]
    fn artwork_selection_prefers_closest_covering_size_and_respects_filter() {
        assert_eq!(select_artwork(&[], 512), None);
        assert_eq!(select_artwork(&[MediaArtwork::new("   ")], 512), None);

        let unsized_art = MediaArtwork::new("https://example.com/default.png");
        assert_eq!(
            select_artwork(&[unsized_art.clone()], 512),
            Some(&unsized_art)
        );

        let small = MediaArtwork::new("https://example.com/96.png").sizes("96x96");
        let multi = MediaArtwork::new("https://example.com/multi.png").sizes("256x256 512x512");
        let huge = MediaArtwork::new("https://example.com/1024.png").sizes("1024x1024");
        let any = MediaArtwork::new("https://example.com/cover.svg").sizes("any");
        let candidates = [
            unsized_art,
            small.clone(),
            huge.clone(),
            multi.clone(),
            any.clone(),
        ];
        assert_eq!(select_artwork(&candidates, 512), Some(&multi));
        assert_eq!(select_artwork(&candidates, 128), Some(&multi));
        assert_eq!(select_artwork(&candidates, 800), Some(&huge));
        assert_eq!(
            select_artwork(&[small.clone(), any.clone()], 512),
            Some(&any)
        );
        assert_eq!(
            select_artwork(
                &[
                    small.clone(),
                    MediaArtwork::new("https://example.com/300.png").sizes("300x300")
                ],
                512
            )
            .map(|a| a.src.as_str()),
            Some("https://example.com/300.png")
        );

        let data_big = MediaArtwork::new("data:image/png;base64,AA==").sizes("512x512");
        let https_small = MediaArtwork::new("https://example.com/128.png").sizes("128x128");
        assert_eq!(
            select_artwork_where(&[data_big, https_small.clone()], 512, |a| {
                a.src.starts_with("https://")
            }),
            Some(&https_small)
        );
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
        assert_eq!(MediaSessionAction::from_name("seekto"), None);
        assert_eq!(MediaSessionAction::from_payload(&EventPayload::None), None);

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
