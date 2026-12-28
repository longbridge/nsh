//! Apps compiled from TypeScript by ts-lite (`nsh-tsl`) in place of QuickJS
//! (feature `tsl`, without `js`): see `nsh_engine::TsLiteApp`.

use std::path::Path;

use nsh_engine::TsLiteApp;

use crate::{AppOptions, AppSource, AssetBase};

/// The app whose entry module is `entry`, with what `nsh.json` beside it
/// says as `nsh dev` hands it to the engine (the main window's attributes,
/// the lifecycle options, the URL schemes, the declared capabilities).
/// Sets `options`' asset base (the entry's directory: the `asset:/` URLs of
/// its imports are paths from there), the window's default size and the
/// app's id `nsh.json` gives; the window's title when `title` is `None`.
pub fn ts_lite_app(
    entry: &Path,
    options: &mut AppOptions,
    title: Option<String>,
) -> Result<AppSource, String> {
    let app = TsLiteApp::read(entry)?;
    options.title = title.unwrap_or(app.title);
    if let Some(size) = app.size {
        options.size = (size.width.as_f32() as i32, size.height.as_f32() as i32);
    }
    if let Some(id) = app.app_id {
        options.app_id = id;
    }
    options.asset_base = app.dir.map(AssetBase::Directory);
    Ok(AppSource::Bundle(app.bundle))
}
