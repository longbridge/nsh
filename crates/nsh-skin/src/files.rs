//! Where a skin's files come from ([`SkinFiles`]): a directory, memory, or
//! a verified `.nshpkg`. Paths are checked before any is read
//! ([`check_path`]).

use std::{borrow::Cow, collections::BTreeMap, path::PathBuf};

use base64::Engine as _;

/// The files of a skin: `skin.json` and what it names, by path relative to
/// the skin (`keys.png`, `shaders/chrome.wgsl`). Paths reach a
/// [`SkinFiles`] only once checked: relative, `/`-separated, without
/// `.`, `..`, `\\`, `:` or empty segments.
pub trait SkinFiles {
    /// The bytes of `path`, or `None` when there is no such file. A file
    /// larger than `limit` bytes may be refused by returning `None` before
    /// it is read whole; the loader checks the length again.
    fn read(&self, path: &str, limit: usize) -> Option<Cow<'_, [u8]>>;

    /// The URI an image or a sound of the skin loads from (`asset:/…`,
    /// `file:…`, or a `data:` URI of `bytes`).
    fn uri(&self, path: &str, bytes: &[u8]) -> String;
}

/// Whether `path` stays inside the skin: relative, `/`-separated, no
/// `.`/`..`/empty segments, no `\\`, `:` (a scheme, a Windows drive or
/// stream) or NUL — the rules `.nshpkg` files follow.
pub(crate) fn check_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 512
        && !path.starts_with('/')
        && !path.contains(['\\', ':', '\0'])
        && path
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != "..")
}

/// The media type of a file of the skin, by its extension.
pub(crate) fn media_type(path: &str) -> &'static str {
    let ext = path.rsplit_once('.').map_or("", |(_, e)| e);
    match ext.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "m4a" => "audio/mp4",
        _ => "application/octet-stream",
    }
}

fn data_uri(path: &str, bytes: &[u8]) -> String {
    format!(
        "data:{};base64,{}",
        media_type(path),
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

/// A skin in a directory, whose images and sounds load from `uri_base` +
/// their path: `asset:/skins/graphite/` for one bundled with the app's
/// assets (read from where they are on disk), `file:///…/` for one
/// installed at run time.
#[derive(Debug, Clone)]
pub struct DirFiles {
    root: PathBuf,
    uri_base: String,
}

impl DirFiles {
    /// The skin in `root`, its files loading from `uri_base` + path.
    pub fn new(root: impl Into<PathBuf>, uri_base: impl Into<String>) -> Self {
        Self {
            root: root.into(),
            uri_base: uri_base.into(),
        }
    }
}

impl SkinFiles for DirFiles {
    fn read(&self, path: &str, limit: usize) -> Option<Cow<'_, [u8]>> {
        if !check_path(path) {
            return None;
        }
        // A symbolic link inside the skin may point out of it: the file
        // is read only where its real path stays under the real root.
        let root = std::fs::canonicalize(&self.root).ok()?;
        let full = std::fs::canonicalize(self.root.join(path)).ok()?;
        if !full.starts_with(&root) {
            return None;
        }
        let meta = std::fs::metadata(&full).ok()?;
        if !meta.is_file() || meta.len() > limit as u64 {
            return None;
        }
        std::fs::read(full).ok().map(Cow::Owned)
    }

    fn uri(&self, path: &str, _: &[u8]) -> String {
        format!("{}{path}", self.uri_base)
    }
}

/// A skin's files in memory (tests, a skin an app made or downloaded and
/// verified itself); images and sounds load from `data:` URIs.
#[derive(Debug, Clone, Default)]
pub struct MemoryFiles {
    files: BTreeMap<String, Vec<u8>>,
}

impl MemoryFiles {
    /// No files.
    pub fn new() -> Self {
        Self::default()
    }

    /// These files and `path` holding `bytes`.
    pub fn with(mut self, path: impl Into<String>, bytes: impl Into<Vec<u8>>) -> Self {
        self.files.insert(path.into(), bytes.into());
        self
    }
}

impl SkinFiles for MemoryFiles {
    fn read(&self, path: &str, _: usize) -> Option<Cow<'_, [u8]>> {
        self.files.get(path).map(|b| Cow::Borrowed(b.as_slice()))
    }

    fn uri(&self, path: &str, bytes: &[u8]) -> String {
        data_uri(path, bytes)
    }
}

/// A skin among a verified package's assets, under `prefix`
/// (`skins/graphite/`): the package's signature, file table and hashes were
/// checked by `nsh_package::TrustStore::verify`, so its bytes are the
/// signer's. Images and sounds load from `data:` URIs of those bytes.
#[cfg(feature = "package")]
#[derive(Debug, Clone, Copy)]
pub struct PackageFiles<'a> {
    package: &'a nsh_package::VerifiedPackage,
    prefix: &'a str,
}

#[cfg(feature = "package")]
impl<'a> PackageFiles<'a> {
    /// The skin under `prefix` (empty: the package's root) among
    /// `package`'s assets.
    pub fn new(package: &'a nsh_package::VerifiedPackage, prefix: &'a str) -> Self {
        Self { package, prefix }
    }
}

#[cfg(feature = "package")]
impl SkinFiles for PackageFiles<'_> {
    fn read(&self, path: &str, _: usize) -> Option<Cow<'_, [u8]>> {
        let full = format!("{}{path}", self.prefix);
        self.package
            .assets
            .iter()
            .find(|(p, _)| *p == full)
            .map(|(_, b)| Cow::Borrowed(b.as_slice()))
    }

    fn uri(&self, path: &str, bytes: &[u8]) -> String {
        data_uri(path, bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside_the_skin() {
        for ok in ["skin.json", "images/keys.png", "a/b/c.wgsl"] {
            assert!(check_path(ok), "{ok}");
        }
        for bad in [
            "",
            "/etc/passwd",
            "../x.png",
            "a/../b.png",
            "./a.png",
            "a//b.png",
            "C:\\x.png",
            "https://example.com/a.png",
            "a\\b.png",
            "a\0b",
        ] {
            assert!(!check_path(bad), "{bad}");
        }
    }

    #[test]
    fn memory_files_load_from_data_uris() {
        let files = MemoryFiles::new().with("a.png", vec![1, 2, 3]);
        assert_eq!(files.read("a.png", 10).as_deref(), Some(&[1u8, 2, 3][..]));
        assert_eq!(files.uri("a.png", &[1, 2, 3]), "data:image/png;base64,AQID");
    }

    #[test]
    fn directories_refuse_large_and_escaping_files() {
        let dir = std::env::temp_dir().join(format!("nsh-skin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.png"), [0u8; 16]).unwrap();
        let files = DirFiles::new(&dir, "asset:/skins/x/");
        assert!(files.read("a.png", 16).is_some());
        assert!(files.read("a.png", 15).is_none(), "over the limit");
        assert!(files.read("../a.png", 16).is_none());
        assert_eq!(files.uri("a.png", &[]), "asset:/skins/x/a.png");
        // A link out of the skin is not followed.
        #[cfg(unix)]
        {
            let outside = dir.with_extension("outside.png");
            std::fs::write(&outside, [0u8; 4]).unwrap();
            std::os::unix::fs::symlink(&outside, dir.join("out.png")).unwrap();
            assert!(
                files.read("out.png", 16).is_none(),
                "a link out of the skin"
            );
            let _ = std::fs::remove_file(outside);
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
