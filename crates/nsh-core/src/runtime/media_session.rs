//! `nsh`'s `MediaSession`: system media controls (`navigator.mediaSession`
//! shape, [`crate::media_session`]). Needs the `mediaSession` capability when
//! the app declares capabilities: reading `metadata` or `playbackState` returns
//! the current value (`null` / `"none"`), while setting `metadata` or
//! `playbackState` or calling `setActionHandler` throws `ERR_ACCESS_DENIED`
//! without it.

use std::{cell::RefCell, rc::Rc};

use crate::{
    element::{
        Arg, CallCx, Callback, CallbackArgs, ClassDef, JsError, JsIn, JsKind, JsObject, JsOwned,
        Local, PropError, Ret, System, TsTypes, module,
    },
    media_session::{
        MediaMetadata, MediaPositionState as CorePositionState, MediaSessionAction,
        MediaSessionActionDetails, MediaSessionPlaybackState,
    },
};

fn granted(sys: &System) -> Result<(), JsError> {
    if sys.access.allows_media_session() {
        return Ok(());
    }
    Err(JsError::access_denied(
        "media session is not granted: add `\"mediaSession\": true` to capabilities in nsh.json",
        "mediaSession",
        "",
    ))
}

/// Where playback stands on the timeline (`MediaSession.setPositionState`).
/// Times are in seconds.
#[derive(Debug, Clone, Copy, JsObject)]
#[prop(exact)]
pub(crate) struct MediaPositionState {
    /// Total duration in seconds (`>= 0`, finite).
    duration: f64,
    /// Playback speed multiplier (finite, non-zero; defaults to `1`).
    #[prop(rename = "playbackRate", skip_none)]
    playback_rate: Option<f64>,
    /// Elapsed position in seconds (`0 <= position <= duration`, finite; defaults to `0`).
    #[prop(skip_none)]
    position: Option<f64>,
}

/// System media controls: Now Playing / Control Center, the notification
/// shade, SMTC, MPRIS, `navigator.mediaSession` and headset transport keys.
#[module]
pub(crate) struct MediaSession;

#[module]
impl MediaSession {
    /// What the app plays (`{ title, artist?, album? }`), or `null` when
    /// cleared. Setting it throws `ERR_ACCESS_DENIED` when the `mediaSession`
    /// capability is not granted.
    #[getter]
    pub(crate) fn metadata(sys: System) -> Option<MediaMetadata> {
        sys.media_session.metadata()
    }

    #[setter]
    pub(crate) fn set_metadata(
        metadata: Option<MediaMetadata>,
        sys: System,
        cx: CallCx<'_>,
    ) -> Result<(), JsError> {
        granted(&sys)?;
        sys.media_session.set_metadata(metadata.clone());
        cx.start(async move {
            crate::element::set_media_metadata_from_js(metadata);
        });
        Ok(())
    }

    /// How playback stands: `"playing"`, `"paused"` or `"none"`. Setting it
    /// throws `ERR_ACCESS_DENIED` when the `mediaSession` capability is not
    /// granted.
    #[getter]
    pub(crate) fn playback_state(sys: System) -> MediaSessionPlaybackState {
        sys.media_session.playback_state()
    }

    #[setter]
    pub(crate) fn set_playback_state(
        state: MediaSessionPlaybackState,
        sys: System,
        cx: CallCx<'_>,
    ) -> Result<(), JsError> {
        granted(&sys)?;
        sys.media_session.set_playback_state(state);
        cx.start(async move {
            crate::element::set_media_playback_state_from_js(state);
        });
        Ok(())
    }

    /// Sets or clears (`null` / omitted) the timeline position state (`duration`,
    /// optional `playbackRate` defaulting to `1`, optional `position` defaulting
    /// to `0`, all in seconds). Throws `ERR_ACCESS_DENIED` when the
    /// `mediaSession` capability is not granted, and `TypeError` for non-finite
    /// values, negative `duration`, zero `playbackRate`, or `position` outside
    /// `[0, duration]`.
    pub(crate) fn set_position_state(
        state: Option<MediaPositionState>,
        sys: System,
        cx: CallCx<'_>,
    ) -> Result<(), JsError> {
        granted(&sys)?;
        let validated = match state {
            Some(input) => Some(
                CorePositionState::try_new(
                    input.duration,
                    input.playback_rate.unwrap_or(1.0),
                    input.position.unwrap_or(0.0),
                )
                .map_err(|msg| JsError::Type(format!("MediaSession.setPositionState: {msg}")))?,
            ),
            None => None,
        };
        sys.media_session.set_position_state(validated);
        cx.start(async move {
            crate::element::set_media_position_state_from_js(validated);
        });
        Ok(())
    }

    /// Sets or clears (`null`) the handler for transport or seek `action`
    /// (`"play"`, `"pause"`, `"stop"`, `"nexttrack"`, `"previoustrack"`,
    /// `"seekto"`, `"seekbackward"` or `"seekforward"`). Seek handlers receive
    /// a `MediaSessionActionDetails` object. Calling it again for the same
    /// action replaces the previous handler. Throws `ERR_ACCESS_DENIED` when
    /// the `mediaSession` capability is not granted.
    pub(crate) fn set_action_handler(
        action: MediaSessionAction,
        handler: ActionHandler,
        sys: System,
        cx: CallCx<'_>,
    ) -> Result<(), JsError> {
        granted(&sys)?;
        let handlers = sys.locals.get::<Handlers>();
        let enabled = handler.0.is_some();
        *handlers.slot(action).borrow_mut() = handler.0;
        let weak = Rc::downgrade(&handlers);
        let forward = enabled.then(|| -> crate::media_session::MediaActionHandler {
            Rc::new(move |details| {
                if let Some(handlers) = weak.upgrade()
                    && let Some(callback) = handlers.slot(action).borrow().clone()
                {
                    let arg = if action.is_seek() || !details.is_empty() {
                        Some(*details)
                    } else {
                        None
                    };
                    callback.post(HandlerArg(arg));
                }
            })
        });
        cx.start(async move {
            crate::element::set_media_action_from_js(action, forward);
        });
        Ok(())
    }
}

/// Optional `MediaSessionActionDetails` argument: passes zero arguments to JS
/// transport handlers (`play`, `pause`, `stop`, `nexttrack`, `previoustrack`)
/// and one details object to seek handlers (`seekto`, `seekbackward`,
/// `seekforward`).
struct HandlerArg(Option<MediaSessionActionDetails>);

impl CallbackArgs for HandlerArg {
    const ARITY: usize = 1;

    fn ts_params(types: &mut TsTypes, names: &[&str]) -> String {
        format!(
            "{}: {}",
            names.first().copied().unwrap_or("details"),
            <MediaSessionActionDetails as Ret>::ts_type(types)
        )
    }

    fn into_js_args<'a>(
        self,
        host: &'a dyn crate::element::JsHost,
    ) -> Result<Vec<JsOwned<'a>>, PropError> {
        match self.0 {
            Some(details) => Ok(vec![<MediaSessionActionDetails as Ret>::into_js(
                details, host,
            )?]),
            None => Ok(Vec::new()),
        }
    }

    fn classes(out: &mut Vec<&'static ClassDef>) {
        <MediaSessionActionDetails as Ret>::classes(out);
    }
}

/// Required `((details: MediaSessionActionDetails) => void) | null` parameter
/// of `MediaSession.setActionHandler`: accepts a function or `null` (rejecting
/// omitted / `undefined` arguments).
pub(crate) struct ActionHandler(Option<Callback<HandlerArg>>);

impl Arg for ActionHandler {
    fn ts_type(types: &mut TsTypes) -> String {
        <Option<Callback<HandlerArg>> as Arg>::ts_type(types)
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        if value.kind() == JsKind::Null {
            return Ok(Self(None));
        }
        Callback::from_js(value)
            .map(|cb| Self(Some(cb)))
            .map_err(|_| value.expected("a function or null"))
    }

    fn classes(_out: &mut Vec<&'static ClassDef>) {}
}

/// One VM's `MediaSession.setActionHandler` callbacks, cleared when the VM
/// closes so QuickJS references do not outlive their runtime.
#[derive(Default)]
struct Handlers([RefCell<Option<Callback<HandlerArg>>>; MediaSessionAction::ALL.len()]);

impl Handlers {
    fn slot(&self, action: MediaSessionAction) -> &RefCell<Option<Callback<HandlerArg>>> {
        &self.0[action.index()]
    }
}

impl Local for Handlers {
    fn close(&self) {
        for slot in &self.0 {
            *slot.borrow_mut() = None;
        }
    }
}
