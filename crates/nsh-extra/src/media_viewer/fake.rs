//! The viewer of headless runs (`nsh test`): the fake
//! `"nsh-extra/media_viewer"` ([`nsh_core::fake`]), which the headless
//! driver installs as the module's backend before the app starts. Until a
//! test answers, there is no viewer: `MediaViewer.available()` resolves
//! `false` and `show` fails with `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`. A
//! test calls it by name (TS `app.fake("nsh-extra/media_viewer", method,
//! args)`, Rust `Headless::call_fake`):
//!
//! - `answer` `[]`: the platform shows a viewer from now on, and the user
//!   closes each at once.
//! - `hold` `[]`: the platform shows a viewer from now on, and the user
//!   leaves each open until `close`.
//! - `close` `[]`: the user closes the viewer left open.
//! - `shown` `[]`: what the app showed, in order:
//!   `[{ files, index }]` (`files` their real paths).

use std::sync::{Arc, Mutex, MutexGuard};

use nsh_core::{JsonValue, fake::Fake};
use tokio::sync::oneshot;

use super::{MediaViewerBackend, ViewerError, ViewerFuture, ViewerRequest};

/// The name tests call the fake by.
pub(crate) const NAME: &str = "nsh-extra/media_viewer";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Answer {
    /// There is no viewer.
    #[default]
    None,
    /// Each viewer closes at once.
    Close,
    /// Each viewer stays open until the test closes it.
    Hold,
}

#[derive(Default)]
struct Viewers {
    answer: Answer,
    shown: Vec<ViewerRequest>,
    /// The viewer left open.
    open: Option<oneshot::Sender<()>>,
}

/// The fake viewer the test answers.
#[derive(Clone, Default)]
pub(crate) struct FakeMediaViewer(Arc<Mutex<Viewers>>);

impl FakeMediaViewer {
    fn viewers(&self) -> MutexGuard<'_, Viewers> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl MediaViewerBackend for FakeMediaViewer {
    fn available(&self) -> bool {
        self.viewers().answer != Answer::None
    }

    fn show(&self, request: ViewerRequest) -> ViewerFuture {
        let mut viewers = self.viewers();
        if viewers.open.as_ref().is_some_and(|open| !open.is_closed()) {
            return Box::pin(std::future::ready(Err(ViewerError::failed(
                "media viewer: a viewer already shows",
            ))));
        }
        if viewers.answer == Answer::None {
            return Box::pin(std::future::ready(Err(super::unavailable())));
        }
        viewers.shown.push(request);
        match viewers.answer {
            Answer::None => Box::pin(std::future::ready(Err(super::unavailable()))),
            Answer::Close => Box::pin(std::future::ready(Ok(()))),
            Answer::Hold => {
                let (open, closed) = oneshot::channel();
                viewers.open = Some(open);
                Box::pin(async move {
                    let _ = closed.await;
                    Ok(())
                })
            }
        }
    }
}

impl Fake for FakeMediaViewer {
    fn install(&self) {
        // A new app: what an earlier one showed is gone.
        *self.viewers() = Viewers::default();
        super::set_backend(Some(Arc::new(self.clone())));
    }

    fn call(&self, method: &str, _args: &[JsonValue]) -> Result<JsonValue, String> {
        match method {
            "answer" => {
                self.viewers().answer = Answer::Close;
                Ok(JsonValue::Null)
            }
            "hold" => {
                self.viewers().answer = Answer::Hold;
                Ok(JsonValue::Null)
            }
            "close" => {
                let open = self.viewers().open.take().ok_or("no viewer is open")?;
                let _ = open.send(());
                Ok(JsonValue::Null)
            }
            "shown" => Ok(JsonValue::Array(
                self.viewers()
                    .shown
                    .iter()
                    .map(|request| {
                        let files: Vec<String> = request
                            .files
                            .iter()
                            .map(|path| path.to_string_lossy().into_owned())
                            .collect();
                        JsonValue::from_iter([
                            ("files", JsonValue::from(files)),
                            ("index", JsonValue::from(request.index)),
                        ])
                    })
                    .collect(),
            )),
            _ => Err(format!(
                "the fake {NAME:?} has no method {method:?} (answer, hold, close, shown)"
            )),
        }
    }
}
