//! `MediaViewer` (feature `media_viewer`): local files the app has
//! (photos, videos, PDFs, documents) previewed full screen with the
//! system's viewer, where the user zooms, swipes between them, plays
//! media and shares or saves them with the system's actions.
//!
//! [`show`] (TS: `MediaViewer.show`) checks the request (1 to
//! [`MAX_FILES`] files by absolute path, the index of the first shown
//! among them; a JS call also checks each file as `fs/promises` reads it,
//! `System::readable_file`) and shows the viewer; it resolves once the
//! user closes it. One viewer shows at a time in the process: a viewer
//! asked while one shows fails.
//!
//! # Platforms
//!
//! - iOS: Quick Look's `QLPreviewController`, presented over the surface's
//!   top controller (`ios.rs`).
//!
//! Elsewhere (macOS, Android, Windows, Linux, the web, the terminal host,
//! headless runs without the fake) there is no viewer: [`available`] is
//! false and [`show`] fails with `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`.
//!
//! Headless runs use the module's fake (`"nsh-extra/media_viewer"`,
//! `fake.rs`), which a test answers through `app.fake`. An embedding
//! app shows files its own way with a [`MediaViewerBackend`]
//! ([`set_backend`]).

pub(crate) mod fake;
#[cfg(target_os = "ios")]
mod ios;
mod js;

use std::{
    fmt,
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{Arc, RwLock},
};

use nsh_core::element::codes;

#[cfg(target_os = "ios")]
use self::ios as platform;
pub(crate) use self::{fake::FakeMediaViewer, js::MediaViewer};

/// The most files one viewer shows.
pub const MAX_FILES: usize = 100;

/// What the viewer shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ViewerRequest {
    /// The files, by absolute path, in the order the user swipes through
    /// them.
    pub files: Vec<PathBuf>,
    /// The index of the file shown first.
    pub index: usize,
}

impl ViewerRequest {
    /// A request without files; give it at least one.
    pub fn new() -> Self {
        Self::default()
    }

    /// Shows the file at `path` (absolute) after those given before.
    pub fn file(mut self, path: impl Into<PathBuf>) -> Self {
        self.files.push(path.into());
        self
    }

    /// Shows the file at `index` first.
    pub fn index(mut self, index: usize) -> Self {
        self.index = index;
        self
    }

    /// Checks the request: 1 to [`MAX_FILES`] files, each by an absolute
    /// path, and an index among them.
    pub(crate) fn check(&self) -> Result<(), String> {
        if self.files.is_empty() {
            return Err("media viewer: give at least one file".into());
        }
        if self.files.len() > MAX_FILES {
            return Err(format!("media viewer: at most {MAX_FILES} files"));
        }
        if let Some(path) = self.files.iter().find(|path| !path.is_absolute()) {
            return Err(format!(
                "media viewer: `{}` is not an absolute path",
                path.display()
            ));
        }
        if self.index >= self.files.len() {
            return Err(format!(
                "media viewer: `index` {} is not among the {} files",
                self.index,
                self.files.len()
            ));
        }
        Ok(())
    }
}

/// Why the viewer was not shown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ViewerError {
    /// A stable code the app can branch on
    /// (`ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`); `None` for other failures.
    pub code: Option<String>,
    /// What went wrong, in words.
    pub message: String,
}

impl ViewerError {
    /// A failure with `message` and no code.
    pub fn failed(message: impl Into<String>) -> Self {
        Self {
            code: None,
            message: message.into(),
        }
    }

    /// There is no viewer here.
    pub fn unavailable(message: impl Into<String>) -> Self {
        Self {
            code: Some(codes::UNAVAILABLE.into()),
            message: message.into(),
        }
    }

    pub(crate) fn to_js(&self) -> nsh_core::element::JsError {
        use nsh_core::element::JsError;
        match &self.code {
            Some(code) => JsError::Error(self.message.clone()).with_code(code),
            None => JsError::Error(self.message.clone()),
        }
    }
}

impl fmt::Display for ViewerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ViewerError {}

/// A viewer shown: it ends once the user closes it.
pub type ViewerFuture = Pin<Box<dyn Future<Output = Result<(), ViewerError>> + Send>>;

/// Shows files in place of the platform's viewer: an embedding app's own,
/// or a test's.
pub trait MediaViewerBackend: Send + Sync {
    /// Whether it shows files ([`available`]).
    fn available(&self) -> bool;

    /// Shows the (checked) request's files; ends once the user closes them.
    fn show(&self, request: ViewerRequest) -> ViewerFuture;
}

/// The backend answering in place of the platform ([`set_backend`]).
static BACKEND: RwLock<Option<Arc<dyn MediaViewerBackend>>> = RwLock::new(None);

/// Shows every viewer with `backend` from now on (`None`: the platform's
/// viewer again). Process-wide, as the platform's viewer is.
pub fn set_backend(backend: Option<Arc<dyn MediaViewerBackend>>) {
    *BACKEND.write().unwrap_or_else(|e| e.into_inner()) = backend;
}

fn backend() -> Option<Arc<dyn MediaViewerBackend>> {
    BACKEND.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Whether the system's viewer shows here (TS: `MediaViewer.available()`):
/// on iOS, or with a [`MediaViewerBackend`] that shows files. In a task.
pub async fn available() -> bool {
    match backend() {
        Some(backend) => backend.available(),
        None => platform::available().await,
    }
}

/// Shows the system's viewer with `request`'s files and resolves once the
/// user closes it. In a task.
pub async fn show(request: ViewerRequest) -> Result<(), ViewerError> {
    request.check().map_err(ViewerError::failed)?;
    match backend() {
        Some(backend) if backend.available() => backend.show(request).await,
        Some(_) => Err(unavailable()),
        None => platform::show(request).await,
    }
}

fn unavailable() -> ViewerError {
    ViewerError::unavailable("media viewer: there is no viewer here")
}

/// Where NSH shows no viewer.
#[cfg(not(target_os = "ios"))]
mod platform {
    use super::{ViewerError, ViewerRequest};

    pub(super) async fn available() -> bool {
        false
    }

    pub(super) async fn show(_: ViewerRequest) -> Result<(), ViewerError> {
        Err(super::unavailable())
    }
}

#[cfg(test)]
mod tests;
