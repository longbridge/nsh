//! System Media Transport Controls (`Command::MediaSession`, `nsh`'s
//! `MediaSession`): `Windows.Media.SystemMediaTransportControls` bound to the
//! surface's top-level `HWND` through `ISystemMediaTransportControlsInterop`.

use std::cell::RefCell;

use nsh_core::{
    EventKind, ROOT_ID,
    media_session::{
        MediaMetadata, MediaPositionState, MediaSessionAction, MediaSessionActionDetails,
        MediaSessionActions, MediaSessionCommand, MediaSessionPlaybackState,
    },
};
use windows::{
    Foundation::{TimeSpan, TypedEventHandler},
    Media::{
        MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs,
        SystemMediaTransportControls, SystemMediaTransportControlsButton,
        SystemMediaTransportControlsButtonPressedEventArgs,
        SystemMediaTransportControlsTimelineProperties,
    },
    Win32::{
        Foundation::HWND,
        System::WinRT::ISystemMediaTransportControlsInterop,
        UI::WindowsAndMessaging::{GA_ROOT, GetAncestor},
    },
    core::{HSTRING, Ref, Result},
};

use crate::surface::Surface;

/// One surface's System Media Transport Controls connection.
#[derive(Default)]
pub(crate) struct Session(RefCell<State>);

/// Default skip offset (seconds) advertised for SMTC rewind / fast-forward.
const DEFAULT_SEEK_OFFSET: f64 = 10.0;
/// 100-nanosecond ticks per second (`windows::Foundation::TimeSpan`).
const TICKS_PER_SECOND: f64 = 10_000_000.0;

#[derive(Default)]
struct State {
    metadata: Option<MediaMetadata>,
    playback: MediaSessionPlaybackState,
    position: Option<MediaPositionState>,
    actions: MediaSessionActions,
    controls: Option<Attached>,
}

struct Attached {
    hwnd: HWND,
    smtc: SystemMediaTransportControls,
    token: i64,
    seek_token: i64,
}

impl Drop for Attached {
    fn drop(&mut self) {
        let _ = self.smtc.RemoveButtonPressed(self.token);
        let _ = self
            .smtc
            .RemovePlaybackPositionChangeRequested(self.seek_token);
        reset_controls(&self.smtc);
    }
}

fn reset_controls(smtc: &SystemMediaTransportControls) {
    if let Ok(updater) = smtc.DisplayUpdater() {
        let _ = updater.ClearAll();
        let _ = updater.Update();
    }
    let _ = smtc.SetPlaybackStatus(MediaPlaybackStatus::Closed);
    let _ = smtc.SetIsPlayEnabled(false);
    let _ = smtc.SetIsPauseEnabled(false);
    let _ = smtc.SetIsStopEnabled(false);
    let _ = smtc.SetIsNextEnabled(false);
    let _ = smtc.SetIsPreviousEnabled(false);
    let _ = smtc.SetIsFastForwardEnabled(false);
    let _ = smtc.SetIsRewindEnabled(false);
    let _ = smtc.SetIsEnabled(false);
}

impl Session {
    /// Clears the surface's media session when an app stops or is replaced.
    pub(crate) fn clear(&self) {
        let mut state = self.0.borrow_mut();
        state.metadata = None;
        state.playback = MediaSessionPlaybackState::None;
        state.position = None;
        state.actions = MediaSessionActions::default();
        state.controls = None;
    }
}

/// Applies `command` to `surface`'s System Media Transport Controls.
pub(crate) fn command(surface: &Surface, command: &MediaSessionCommand) {
    let mut state = surface.media_session.0.borrow_mut();
    match command {
        MediaSessionCommand::SetMetadata(metadata) => {
            state.metadata = metadata.clone();
        }
        MediaSessionCommand::SetPlaybackState(playback) => {
            state.playback = *playback;
        }
        MediaSessionCommand::SetPositionState(position) => {
            state.position = *position;
        }
        MediaSessionCommand::SetActions(actions) => {
            state.actions = *actions;
        }
        _ => return,
    }
    if let Err(error) = sync(surface, &mut state) {
        log::warn!("mediaSession: {error}");
    }
}

fn top_window(surface: &Surface) -> Option<HWND> {
    let hwnd = surface.hwnd();
    if hwnd.is_invalid() {
        return None;
    }
    // SAFETY: plain call on a live window handle; `GetAncestor` returns null
    // when `hwnd` is invalid.
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    Some(if root.is_invalid() { hwnd } else { root })
}

fn map_button(button: SystemMediaTransportControlsButton) -> Option<MediaSessionAction> {
    if button == SystemMediaTransportControlsButton::Play {
        Some(MediaSessionAction::Play)
    } else if button == SystemMediaTransportControlsButton::Pause {
        Some(MediaSessionAction::Pause)
    } else if button == SystemMediaTransportControlsButton::Stop {
        Some(MediaSessionAction::Stop)
    } else if button == SystemMediaTransportControlsButton::Next {
        Some(MediaSessionAction::NextTrack)
    } else if button == SystemMediaTransportControlsButton::Previous {
        Some(MediaSessionAction::PreviousTrack)
    } else if button == SystemMediaTransportControlsButton::FastForward {
        Some(MediaSessionAction::SeekForward)
    } else if button == SystemMediaTransportControlsButton::Rewind {
        Some(MediaSessionAction::SeekBackward)
    } else {
        None
    }
}

fn seconds_to_timespan(seconds: f64) -> TimeSpan {
    let ticks = (seconds.max(0.0) * TICKS_PER_SECOND).round();
    TimeSpan {
        Duration: ticks.clamp(0.0, i64::MAX as f64) as i64,
    }
}

fn timespan_to_seconds(span: TimeSpan) -> Option<f64> {
    if span.Duration < 0 {
        return None;
    }
    Some(span.Duration as f64 / TICKS_PER_SECOND)
}

fn map_status(playback: MediaSessionPlaybackState, has_metadata: bool) -> MediaPlaybackStatus {
    match playback {
        MediaSessionPlaybackState::Playing => MediaPlaybackStatus::Playing,
        MediaSessionPlaybackState::Paused => MediaPlaybackStatus::Paused,
        MediaSessionPlaybackState::None if has_metadata => MediaPlaybackStatus::Stopped,
        MediaSessionPlaybackState::None => MediaPlaybackStatus::Closed,
        _ => MediaPlaybackStatus::Closed,
    }
}

fn attach(surface: &Surface, hwnd: HWND) -> Result<Attached> {
    let interop = windows::core::factory::<
        SystemMediaTransportControls,
        ISystemMediaTransportControlsInterop,
    >()?;
    // SAFETY: `hwnd` is a live top-level window of this process.
    let smtc: SystemMediaTransportControls = unsafe { interop.GetForWindow(hwnd) }?;
    let ui = surface.ui_thread();
    let key = surface.key();
    let handler = TypedEventHandler::<
        SystemMediaTransportControls,
        SystemMediaTransportControlsButtonPressedEventArgs,
    >::new(
        move |_sender: Ref<SystemMediaTransportControls>,
              args: Ref<SystemMediaTransportControlsButtonPressedEventArgs>| {
            let Some(args) = args.as_ref() else {
                return Ok(());
            };
            let Some(action) = map_button(args.Button()?) else {
                return Ok(());
            };
            let payload = match action {
                MediaSessionAction::SeekBackward | MediaSessionAction::SeekForward => action
                    .payload_with(&MediaSessionActionDetails::seek_offset(DEFAULT_SEEK_OFFSET)),
                _ => action.payload(),
            };
            let deliver = move || {
                if let Some(surface) = Surface::by_key(key) {
                    surface.event(ROOT_ID, EventKind::MediaSession, payload);
                }
            };
            if ui.is_current() {
                deliver();
            } else {
                ui.invoke(deliver);
            }
            Ok(())
        },
    );
    let token = smtc.ButtonPressed(&handler)?;
    let seek_ui = surface.ui_thread();
    let seek_key = surface.key();
    let seek_handler = TypedEventHandler::<
        SystemMediaTransportControls,
        PlaybackPositionChangeRequestedEventArgs,
    >::new(
        move |_sender: Ref<SystemMediaTransportControls>,
              args: Ref<PlaybackPositionChangeRequestedEventArgs>| {
            let Some(args) = args.as_ref() else {
                return Ok(());
            };
            let Some(secs) = timespan_to_seconds(args.RequestedPlaybackPosition()?) else {
                return Ok(());
            };
            let payload =
                MediaSessionAction::SeekTo.payload_with(&MediaSessionActionDetails::seek_to(secs));
            let deliver = move || {
                if let Some(surface) = Surface::by_key(seek_key) {
                    surface.event(ROOT_ID, EventKind::MediaSession, payload);
                }
            };
            if seek_ui.is_current() {
                deliver();
            } else {
                seek_ui.invoke(deliver);
            }
            Ok(())
        },
    );
    let seek_token = smtc.PlaybackPositionChangeRequested(&seek_handler)?;
    Ok(Attached {
        hwnd,
        smtc,
        token,
        seek_token,
    })
}

fn sync(surface: &Surface, state: &mut State) -> Result<()> {
    let active = state.metadata.is_some()
        || state.playback != MediaSessionPlaybackState::None
        || state.position.is_some()
        || state.actions.any();
    if !active {
        state.controls = None;
        return Ok(());
    }
    let Some(hwnd) = top_window(surface) else {
        return Ok(());
    };
    if state.controls.as_ref().is_none_or(|c| c.hwnd != hwnd) {
        state.controls = Some(attach(surface, hwnd)?);
    }
    let smtc = &state.controls.as_ref().expect("attached").smtc;
    smtc.SetIsEnabled(true)?;
    smtc.SetIsPlayEnabled(state.actions.play)?;
    smtc.SetIsPauseEnabled(state.actions.pause)?;
    smtc.SetIsStopEnabled(state.actions.stop)?;
    smtc.SetIsNextEnabled(state.actions.next_track)?;
    smtc.SetIsPreviousEnabled(state.actions.previous_track)?;
    smtc.SetIsFastForwardEnabled(state.actions.seek_forward)?;
    smtc.SetIsRewindEnabled(state.actions.seek_backward)?;
    smtc.SetPlaybackStatus(map_status(state.playback, state.metadata.is_some()))?;

    let timeline = SystemMediaTransportControlsTimelineProperties::new()?;
    let zero = TimeSpan { Duration: 0 };
    if let Some(pos) = state.position {
        let end = seconds_to_timespan(pos.duration);
        let current = seconds_to_timespan(pos.position);
        timeline.SetStartTime(zero)?;
        timeline.SetEndTime(end)?;
        timeline.SetMinSeekTime(zero)?;
        timeline.SetMaxSeekTime(end)?;
        timeline.SetPosition(current)?;
    } else {
        timeline.SetStartTime(zero)?;
        timeline.SetEndTime(zero)?;
        timeline.SetMinSeekTime(zero)?;
        timeline.SetMaxSeekTime(zero)?;
        timeline.SetPosition(zero)?;
    }
    let _ = smtc.UpdateTimelineProperties(&timeline);

    let updater = smtc.DisplayUpdater()?;
    match &state.metadata {
        Some(metadata) => {
            updater.SetType(MediaPlaybackType::Music)?;
            let music = updater.MusicProperties()?;
            music.SetTitle(&HSTRING::from(&metadata.title))?;
            music.SetArtist(&HSTRING::from(metadata.artist.as_deref().unwrap_or("")))?;
            music.SetAlbumTitle(&HSTRING::from(metadata.album.as_deref().unwrap_or("")))?;
            updater.Update()?;
        }
        None => {
            updater.ClearAll()?;
            updater.Update()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;

    use super::*;
    use crate::app::{AppOptions, AppView};

    #[test]
    fn maps_transport_buttons_and_playback_statuses() {
        assert_eq!(
            map_button(SystemMediaTransportControlsButton::Play),
            Some(MediaSessionAction::Play)
        );
        assert_eq!(
            map_button(SystemMediaTransportControlsButton::Pause),
            Some(MediaSessionAction::Pause)
        );
        assert_eq!(
            map_button(SystemMediaTransportControlsButton::Stop),
            Some(MediaSessionAction::Stop)
        );
        assert_eq!(
            map_button(SystemMediaTransportControlsButton::Next),
            Some(MediaSessionAction::NextTrack)
        );
        assert_eq!(
            map_button(SystemMediaTransportControlsButton::Previous),
            Some(MediaSessionAction::PreviousTrack)
        );
        assert_eq!(
            map_button(SystemMediaTransportControlsButton::FastForward),
            Some(MediaSessionAction::SeekForward)
        );
        assert_eq!(
            map_button(SystemMediaTransportControlsButton::Rewind),
            Some(MediaSessionAction::SeekBackward)
        );
        assert_eq!(
            map_button(SystemMediaTransportControlsButton::ChannelUp),
            None
        );
        assert_eq!(seconds_to_timespan(12.5).Duration, 125_000_000);
        assert_eq!(
            timespan_to_seconds(TimeSpan {
                Duration: 42_500_000
            }),
            Some(4.25)
        );
        assert_eq!(timespan_to_seconds(TimeSpan { Duration: -1 }), None);

        assert_eq!(
            map_status(MediaSessionPlaybackState::Playing, false),
            MediaPlaybackStatus::Playing
        );
        assert_eq!(
            map_status(MediaSessionPlaybackState::Paused, true),
            MediaPlaybackStatus::Paused
        );
        assert_eq!(
            map_status(MediaSessionPlaybackState::None, true),
            MediaPlaybackStatus::Stopped
        );
        assert_eq!(
            map_status(MediaSessionPlaybackState::None, false),
            MediaPlaybackStatus::Closed
        );
    }

    #[test]
    fn smtc_updates_metadata_playback_and_actions_on_a_window_and_resets_on_clear() {
        let view = AppView::new(
            None,
            AppOptions {
                size: (240, 160),
                skip_taskbar: true,
                ..Default::default()
            },
        )
        .unwrap();
        let surface = view.surface();
        assert!(!surface.environment.get().media_session);

        // Headless Windows Server runners may omit the SMTC media broker.
        let probe = windows::core::factory::<
            SystemMediaTransportControls,
            ISystemMediaTransportControlsInterop,
        >()
        .and_then(|interop| {
            // SAFETY: the test's own live top-level window.
            unsafe { interop.GetForWindow::<SystemMediaTransportControls>(view.hwnd()) }
        });
        if let Err(error) = probe {
            log::info!("skipping window-bound SMTC test (service unavailable): {error}");
            // SAFETY: the test's own window.
            let _ = unsafe { DestroyWindow(view.hwnd()) };
            return;
        }

        command(
            surface,
            &MediaSessionCommand::SetMetadata(Some(
                MediaMetadata::new("Nightfall")
                    .artist("Signal")
                    .album("Horizons"),
            )),
        );
        command(
            surface,
            &MediaSessionCommand::SetPlaybackState(MediaSessionPlaybackState::Playing),
        );
        let mut actions = MediaSessionActions::new(true, true, false);
        actions.set(MediaSessionAction::NextTrack, true);
        actions.set(MediaSessionAction::SeekForward, true);
        actions.set(MediaSessionAction::SeekBackward, true);
        command(surface, &MediaSessionCommand::SetActions(actions));
        command(
            surface,
            &MediaSessionCommand::SetPositionState(Some(
                MediaPositionState::try_new(240.0, 1.0, 30.0).unwrap(),
            )),
        );

        {
            let state = surface.media_session.0.borrow();
            let smtc = &state.controls.as_ref().expect("SMTC attached").smtc;
            assert!(smtc.IsEnabled().unwrap());
            assert!(smtc.IsPlayEnabled().unwrap());
            assert!(smtc.IsPauseEnabled().unwrap());
            assert!(!smtc.IsStopEnabled().unwrap());
            assert!(smtc.IsNextEnabled().unwrap());
            assert!(!smtc.IsPreviousEnabled().unwrap());
            assert!(smtc.IsFastForwardEnabled().unwrap());
            assert!(smtc.IsRewindEnabled().unwrap());
            assert_eq!(smtc.PlaybackStatus().unwrap(), MediaPlaybackStatus::Playing);
            let music = smtc.DisplayUpdater().unwrap().MusicProperties().unwrap();
            assert_eq!(music.Title().unwrap(), "Nightfall");
            assert_eq!(music.Artist().unwrap(), "Signal");
            assert_eq!(music.AlbumTitle().unwrap(), "Horizons");
        }

        // Clearing everything detaches and disables SMTC.
        command(surface, &MediaSessionCommand::SetMetadata(None));
        command(
            surface,
            &MediaSessionCommand::SetPlaybackState(MediaSessionPlaybackState::None),
        );
        command(surface, &MediaSessionCommand::SetPositionState(None));
        command(
            surface,
            &MediaSessionCommand::SetActions(MediaSessionActions::default()),
        );
        assert!(surface.media_session.0.borrow().controls.is_none());

        let interop = windows::core::factory::<
            SystemMediaTransportControls,
            ISystemMediaTransportControlsInterop,
        >()
        .unwrap();
        // SAFETY: the test's own live top-level window.
        let smtc: SystemMediaTransportControls =
            unsafe { interop.GetForWindow(view.hwnd()) }.unwrap();
        assert!(!smtc.IsEnabled().unwrap());

        // SAFETY: the test's own window.
        let _ = unsafe { DestroyWindow(view.hwnd()) };
    }
}
