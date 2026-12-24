//! Asset imports (`import icon from "./icon.svg"`) as the bundler gives
//! them (`nsh-bundler`'s `plugin.rs`): an image is an `ImageAsset` (its
//! `asset:/` URL and size in points), audio and video their URL, a font
//! its family name (the engine loads it, `App::take_fonts`).
//!
//! Temporary (`docs/nsh-integration.md`): no density siblings (`scales`),
//! no `?url` imports, and the URL is the file's path from the app's root
//! (the files are not shipped: the engine reads them where they are).

use std::path::Path;

const IMAGES: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "heic", "svg"];
const MEDIA: &[&str] = &["wav", "m4a", "aac", "mp3", "mp4", "mov", "m4v", "webm"];
const FONTS: &[&str] = &["ttf", "otf", "woff", "woff2"];

/// The module of asset `path` of the app whose root is `root`; `None` for
/// other files.
pub(crate) fn module(root: &Path, path: &str) -> Option<String> {
    let file = Path::new(path);
    let ext = file.extension()?.to_str()?.to_ascii_lowercase();
    let rel = file
        .strip_prefix(root)
        .unwrap_or(file)
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");
    let url = format!("asset:/{rel}");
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
        return Some(format!(
            "const url: string = {url:?};\nexport default url;\n"
        ));
    }
    if !IMAGES.contains(&ext.as_str()) {
        return None;
    }
    let (w, h) = if ext == "svg" {
        std::fs::read_to_string(file)
            .ok()
            .and_then(|text| svg_size(&text))
            .unwrap_or((0.0, 0.0))
    } else {
        imagesize::size(file)
            .map(|s| (s.width as f64, s.height as f64))
            .unwrap_or((0.0, 0.0))
    };
    Some(format!(
        "import type {{ ImageAsset }} from \"nsh:types\";\n\
         const asset: ImageAsset = {{ url: {url:?}, size: {{ width: {w}, height: {h} }} }};\n\
         export default asset;\n"
    ))
}

/// An SVG's size from its root's `width` and `height`, else its `viewBox`.
fn svg_size(text: &str) -> Option<(f64, f64)> {
    let start = text.find("<svg")?;
    let tag = &text[start..start + text[start..].find('>')?];
    let attr = |name: &str| -> Option<&str> {
        let at = tag.find(&format!(" {name}=\""))? + name.len() + 3;
        Some(&tag[at..at + tag[at..].find('"')?])
    };
    let number = |v: &str| -> Option<f64> { v.trim().trim_end_matches("px").parse().ok() };
    if let (Some(w), Some(h)) = (
        attr("width").and_then(number),
        attr("height").and_then(number),
    ) {
        return Some((w, h));
    }
    let view: Vec<f64> = attr("viewBox")?
        .split([' ', ','])
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse().ok())
        .collect();
    (view.len() == 4).then(|| (view[2], view[3]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_sizes() {
        assert_eq!(
            svg_size(r#"<svg xmlns="x" width="24" height="16px">"#),
            Some((24.0, 16.0))
        );
        assert_eq!(
            svg_size(r#"<?xml?><svg viewBox="0 0 32 20">"#),
            Some((32.0, 20.0))
        );
    }

    #[test]
    fn modules() {
        let root = Path::new("/app");
        let m = module(root, "/app/sounds/tap.wav").unwrap();
        assert!(m.contains("\"asset:/sounds/tap.wav\""), "{m}");
        assert!(module(root, "/app/a.ts").is_none());
    }
}
