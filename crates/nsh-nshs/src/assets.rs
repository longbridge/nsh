//! Asset imports (`import icon from "./icon.svg"`) as the bundler gives
//! them (`nsh-bundler`'s `plugin.rs`): an image is an `ImageAsset` (its
//! `asset:/` URL and size in points), audio and video their URL, a font
//! its family name (the engine loads it, `App::take_fonts`).
//!
//! An import of any file with `?url` is its URL, as its text. The URL is the
//! file's path from the app's root, or `@<package>/` and its path in the
//! nshm outside that root it is in: the files are not shipped, the engine
//! reads them where they are.

use std::path::{Path, PathBuf};

const IMAGES: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "heic", "svg"];
const MEDIA: &[&str] = &["wav", "m4a", "aac", "mp3", "mp4", "mov", "m4v", "webm"];
const FONTS: &[&str] = &["ttf", "otf", "woff", "woff2"];

/// The module of asset `path` of the app whose root is `root` and whose nshm
/// are in `nshm` (`resolve::Settings::nshm`), its URL beginning with
/// `prefix`; `None` for other files.
pub(crate) fn module(
    root: &Path,
    nshm: &[(String, PathBuf)],
    prefix: &str,
    path: &str,
) -> Option<String> {
    // (Of the file's name with the extension a module's has.)
    let named = path.strip_suffix(".ts").unwrap_or(path);
    let (path, by_url) = match named.strip_suffix("?url") {
        Some(file) => (file, true),
        None => (path, false),
    };
    let file = Path::new(path);
    if by_url && !file.is_file() {
        return None;
    }
    let ext = (file.extension().and_then(|e| e.to_str()))
        .unwrap_or_default()
        .to_ascii_lowercase();
    let (package, rel) = match file.strip_prefix(root) {
        Ok(rel) => (String::new(), rel),
        Err(_) => (nshm.iter())
            .find_map(|(name, dir)| Some((format!("@{name}/"), file.strip_prefix(dir).ok()?)))
            .unwrap_or((String::new(), file)),
    };
    let rel = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");
    let url = format!("asset:/{prefix}{package}{rel}");
    if by_url {
        return Some(url_module(&url));
    }
    // A font is its family name; the runtime has the engine load it.
    if FONTS.contains(&ext.as_str()) {
        let family = std::fs::read(file)
            .ok()
            .and_then(|data| nsh_core::font_family(&data).ok())
            .unwrap_or_default();
        return Some(format!(
            "import {{ font }} from \"nsh:rt\";\nconst family: string = font({url:?}, {family:?});\nexport default family;\n"
        ));
    }
    if MEDIA.contains(&ext.as_str()) {
        return Some(url_module(&url));
    }
    if !IMAGES.contains(&ext.as_str()) {
        return None;
    }
    let (w, h) = if ext == "svg" {
        (std::fs::read(file).ok())
            .and_then(|data| nsh_core::svg::size(&data).ok())
            .map_or((0.0, 0.0), |s| (s.width.0 as f64, s.height.0 as f64))
    } else {
        imagesize::size(file)
            .map(|s| (s.width as f64, s.height as f64))
            .unwrap_or((0.0, 0.0))
    };
    let scales = match scales(file, &ext) {
        others if others.is_empty() => String::new(),
        others => format!(", scales: [1, {}]", others.join(", ")),
    };
    Some(format!(
        "import type {{ ImageAsset }} from \"nsh:types\";\n\
         const asset: ImageAsset = {{ url: {url:?}, size: {{ width: {w}, height: {h} }}{scales} }};\n\
         export default asset;\n"
    ))
}

/// The module whose default export is `url`.
fn url_module(url: &str) -> String {
    format!("const url: string = {url:?};\nexport default url;\n")
}

/// The pixel densities above 1 image `file` ships in: those of the files
/// `<name>@<scale>x.<ext>` next to it.
fn scales(file: &Path, ext: &str) -> Vec<String> {
    let Some(stem) = file.file_stem().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    let written = file.extension().and_then(|e| e.to_str()).unwrap_or(ext);
    if ext == "svg" || (nsh_core::IMAGE_SCALES.iter()).any(|s| stem.ends_with(&format!("@{s}x"))) {
        return Vec::new();
    }
    (nsh_core::IMAGE_SCALES.iter())
        .filter(|s| **s > 1.0)
        .filter(|s| {
            let sibling = format!("{stem}@{s}x.{written}");
            file.with_file_name(sibling).is_file()
        })
        .map(f32::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modules() {
        let root = Path::new("/app");
        let nshm = [("acme-ui".to_owned(), PathBuf::from("/home/nshms/ui/1.0.0"))];
        let m = module(root, &nshm, "", "/app/sounds/tap.wav").unwrap();
        assert!(m.contains("\"asset:/sounds/tap.wav\""), "{m}");
        assert!(module(root, &nshm, "", "/app/a.ts").is_none());
        // An nshm's, as the bundler names it.
        let m = module(root, &nshm, "", "/home/nshms/ui/1.0.0/src/tap.wav").unwrap();
        assert!(m.contains("\"asset:/@acme-ui/src/tap.wav\""), "{m}");
    }
}
