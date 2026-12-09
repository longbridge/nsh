//! `MediaViewer`'s JS face (TS: `import { MediaViewer } from "nsh-extra"`).

use nsh_core::prelude::*;

use super::{MAX_FILES, ViewerRequest};

/// The system's full-screen viewer for local files: photos, videos, PDFs
/// and documents the user zooms, swipes through, plays and shares (Quick
/// Look on iOS). Each file is checked against `capabilities.fs.read` as
/// `fs/promises` reads it.
#[module]
pub(crate) struct MediaViewer;

#[module]
impl MediaViewer {
    /// Resolves with whether the viewer shows here: `true` on iOS;
    /// `false` elsewhere, where `show` rejects with
    /// `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`.
    pub(crate) async fn available() -> bool {
        super::available().await
    }

    /// Shows `files` (absolute paths, or `${dataDir}/…`) in the system's
    /// viewer, starting at `index` (0 when not given), and resolves once
    /// the user closes it. Rejects with a `TypeError` for no files, a
    /// `RangeError` for more than 100 or an index outside them,
    /// `ERR_ACCESS_DENIED` when a file's `fs.read` grant is missing,
    /// `ENOENT` for a file that does not exist, an `Error` while another
    /// viewer shows, and `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM` where there
    /// is no viewer.
    pub(crate) fn show(options: ShowOptions, sys: System) -> Result<Later<()>, JsError> {
        let request = options.request(&sys)?;
        Ok(Later::new(async move {
            super::show(request).await.map_err(|error| error.to_js())
        }))
    }
}

/// What `MediaViewer.show` shows.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[prop(exact)]
pub(crate) struct ShowOptions {
    /// The files, in the order the user swipes through them: absolute paths
    /// or `${dataDir}/…`, each granted by `capabilities.fs.read`.
    files: Vec<String>,
    /// The index of the file shown first (0 when not given).
    index: Option<u32>,
}

impl ShowOptions {
    fn request(self, sys: &System) -> Result<ViewerRequest, JsError> {
        if self.files.is_empty() {
            return Err(JsError::Type("media viewer: give at least one file".into()));
        }
        if self.files.len() > MAX_FILES {
            return Err(JsError::Range(format!(
                "media viewer: at most {MAX_FILES} files"
            )));
        }
        let index = self.index.unwrap_or(0) as usize;
        if index >= self.files.len() {
            return Err(JsError::Range(format!(
                "media viewer: `index` {index} is not among the {} files",
                self.files.len()
            )));
        }
        let mut request = ViewerRequest::new().index(index);
        for file in &self.files {
            request.files.push(sys.readable_file(file)?);
        }
        request.check().map_err(JsError::Type)?;
        Ok(request)
    }
}
