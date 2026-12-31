//! The URLs of an app's modules (`import.meta.url`).

/// WHATWG URL path percent-encode set plus `%` and path separators, so literal
/// filesystem characters (` `, `#`, `?`, `%`, non-ASCII) survive a `file:` URL
/// -> `fileURLToPath` round trip intact.
const FILE_PATH_SEGMENT: &percent_encoding::AsciiSet = &percent_encoding::CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'/')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'\\')
    .add(b'`')
    .add(b'{')
    .add(b'}');

fn encode_segment(segment: &str) -> percent_encoding::PercentEncode<'_> {
    percent_encoding::utf8_percent_encode(segment, FILE_PATH_SEGMENT)
}

fn encode_relative_path(path: &str) -> String {
    path.split('/')
        .map(|seg| match seg {
            "" | "." | ".." => std::borrow::Cow::Borrowed(seg),
            _ => std::borrow::Cow::Owned(encode_segment(seg).to_string()),
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Normalizes path segments separated by `/` (and `\` for Windows paths),
/// collapsing `.`, `..`, and empty interior segments while preserving a
/// trailing separator when present.
fn normalize_path_segments(rest: &str, windows: bool) -> Vec<&str> {
    let trailing_sep = rest.ends_with('/') || (windows && rest.ends_with('\\'));
    let mut out = Vec::new();
    for part in rest.split(|c| c == '/' || (windows && c == '\\')) {
        match part {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            seg => out.push(seg),
        }
    }
    if trailing_sep {
        out.push("");
    }
    out
}

/// Converts an absolute POSIX (`/…`), Windows drive (`C:/…`, `C:\…`,
/// `\\?\C:\…`, `//?/C:/…`), or Windows UNC (`//host/share/…`,
/// `\\host\share\…`, `\\?\UNC\host\share\…`, `//?/UNC/host/share/…`)
/// filesystem path into a `file:` URL. Returns `None` for relative paths.
fn absolute_file_url(path: &str) -> Option<url::Url> {
    use std::fmt::Write as _;

    if let Some(rest) = path
        .strip_prefix(r"\\?\")
        .or_else(|| path.strip_prefix("//?/"))
    {
        if let Some(unc) = rest
            .get(..4)
            .filter(|p| p.eq_ignore_ascii_case("unc\\") || p.eq_ignore_ascii_case("unc/"))
            .map(|_| &rest[4..])
        {
            return unc_file_url(unc);
        }
        return windows_drive_file_url(rest);
    }

    if let Some(url) = windows_drive_file_url(path) {
        return Some(url);
    }

    if let Some(rest) = path.strip_prefix(r"\\").or_else(|| path.strip_prefix("//"))
        && let Some(url) = unc_file_url(rest)
    {
        return Some(url);
    }

    if let Some(rest) = path.strip_prefix('/') {
        let segments = normalize_path_segments(rest, false);
        let mut raw = String::from("file://");
        if segments.is_empty() {
            raw.push('/');
        } else {
            for seg in segments {
                let _ = write!(raw, "/{}", encode_segment(seg));
            }
        }
        return url::Url::parse(&raw).ok();
    }

    None
}

fn windows_drive_file_url(path: &str) -> Option<url::Url> {
    use std::fmt::Write as _;

    let bytes = path.as_bytes();
    if bytes.len() < 3
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || !matches!(bytes[2], b'/' | b'\\')
    {
        return None;
    }
    let drive = bytes[0] as char;
    let segments = normalize_path_segments(&path[3..], true);
    let mut raw = format!("file:///{drive}:");
    if segments.is_empty() {
        raw.push('/');
    } else {
        for seg in segments {
            let _ = write!(raw, "/{}", encode_segment(seg));
        }
    }
    url::Url::parse(&raw).ok()
}

fn unc_file_url(rest: &str) -> Option<url::Url> {
    use std::fmt::Write as _;

    let sep = rest.find(['/', '\\'])?;
    let host = &rest[..sep];
    if host.is_empty() {
        return None;
    }
    let after_host = &rest[sep + 1..];
    let (share, tail) = match after_host.find(['/', '\\']) {
        Some(i) => (&after_host[..i], Some(&after_host[i + 1..])),
        None => (after_host, None),
    };
    if share.is_empty() {
        return None;
    }
    let mut base = url::Url::parse("file:///").ok()?;
    base.set_host(Some(host)).ok()?;
    let mut raw = base.as_str().trim_end_matches('/').to_owned();
    let _ = write!(raw, "/{}", encode_segment(share));
    if let Some(tail) = tail {
        let segments = normalize_path_segments(tail, true);
        if segments.is_empty() {
            raw.push('/');
        } else {
            for seg in segments {
                let _ = write!(raw, "/{}", encode_segment(seg));
            }
        }
    }
    url::Url::parse(&raw).ok()
}

/// What `import.meta.url` of the app's module `path` is, against `base`: the
/// path is relative to the app's directory, or absolute for a module
/// outside it.
/// On native hosts (`native == true`), absolute filesystem paths become
/// `file:` URLs directly instead of being joined onto `base` (which would
/// misparse Windows drive letters like `D:/...` as URL schemes or prepend
/// `asset:/` on POSIX).
pub fn resolve(path: &str, base: Option<&url::Url>, native: bool) -> String {
    if native && let Some(url) = absolute_file_url(path) {
        return url.into();
    }
    let encoded = encode_relative_path(path);
    base.and_then(|base| base.join(&encoded).ok())
        .map_or_else(|| format!("asset:/{encoded}"), String::from)
}

/// [`resolve`] on a native host: against the app's directory, else the
/// page's URL, else `asset:/`.
#[cfg(not(target_arch = "wasm32"))]
pub fn of(path: &str, directory: Option<&std::path::Path>, page: Option<&str>) -> String {
    let base = directory
        .and_then(|dir| url::Url::from_directory_path(dir).ok())
        .or_else(|| url::Url::parse(page?).ok())
        .or_else(|| url::Url::parse("asset:/").ok());
    resolve(path, base.as_ref(), true)
}

#[cfg(test)]
mod tests {
    #[test]
    fn meta_url_resolves_relative_paths_against_base() {
        let file_base = url::Url::parse("file:///D:/my%20app/").unwrap();
        let web_base = url::Url::parse("https://example.com/app/index.html").unwrap();
        let asset_base = url::Url::parse("asset:/").unwrap();

        assert_eq!(
            super::resolve("App.tsx", Some(&file_base), true),
            "file:///D:/my%20app/App.tsx"
        );
        assert_eq!(
            super::resolve("lib/my helper #1 100%.ts", Some(&file_base), true),
            "file:///D:/my%20app/lib/my%20helper%20%231%20100%25.ts"
        );
        assert_eq!(
            super::resolve("../shared/util.ts", Some(&file_base), true),
            "file:///D:/shared/util.ts"
        );
        assert_eq!(
            super::resolve("App.tsx", Some(&web_base), false),
            "https://example.com/app/App.tsx"
        );
        assert_eq!(
            super::resolve("lib/helper.js", Some(&asset_base), true),
            "asset:/lib/helper.js"
        );
        assert_eq!(
            super::resolve("lib/my helper.js", Some(&asset_base), true),
            "asset:/lib/my%20helper.js"
        );
    }

    #[test]
    fn meta_url_converts_absolute_posix_paths_to_file_urls() {
        let asset_base = url::Url::parse("asset:/").unwrap();
        let file_base = url::Url::parse("file:///other/app/").unwrap();

        assert_eq!(
            super::resolve(
                "/home/alice/project/tests/foo.test.ts",
                Some(&asset_base),
                true,
            ),
            "file:///home/alice/project/tests/foo.test.ts"
        );
        assert_eq!(
            super::resolve(
                "/home/alice/project/tests/foo.test.ts",
                Some(&file_base),
                true,
            ),
            "file:///home/alice/project/tests/foo.test.ts"
        );
        assert_eq!(
            super::resolve("/home/alice/my dir/a #1 100%.ts", Some(&asset_base), true,),
            "file:///home/alice/my%20dir/a%20%231%20100%25.ts"
        );
        assert_eq!(super::resolve("/", Some(&asset_base), true), "file:///");
        assert_eq!(
            super::resolve("/a/b/../c/", Some(&asset_base), true),
            "file:///a/c/"
        );
        assert_eq!(
            super::resolve("///foo/bar.ts", Some(&asset_base), true),
            "file:///foo/bar.ts"
        );
    }

    #[test]
    fn meta_url_converts_windows_drive_and_unc_paths_to_file_urls() {
        let asset_base = url::Url::parse("asset:/").unwrap();
        let file_base = url::Url::parse("file:///C:/app/").unwrap();

        assert_eq!(
            super::resolve("D:/foo/bar.ts", Some(&asset_base), true),
            "file:///D:/foo/bar.ts"
        );
        assert_eq!(
            super::resolve("D:/foo/bar.ts", Some(&file_base), true),
            "file:///D:/foo/bar.ts"
        );
        assert_eq!(
            super::resolve(r"d:\My Docs\中文 #1 100%.ts", Some(&asset_base), true),
            "file:///d:/My%20Docs/%E4%B8%AD%E6%96%87%20%231%20100%25.ts"
        );
        assert_eq!(
            super::resolve("C:/", Some(&asset_base), true),
            "file:///C:/"
        );
        assert_eq!(
            super::resolve("D:/a/../../b.ts", Some(&asset_base), true),
            "file:///D:/b.ts"
        );
        assert_eq!(
            super::resolve(r"\\?\D:\foo\my file.ts", Some(&asset_base), true),
            "file:///D:/foo/my%20file.ts"
        );
        assert_eq!(
            super::resolve("//?/D:/foo/my file.ts", Some(&asset_base), true),
            "file:///D:/foo/my%20file.ts"
        );
        assert_eq!(
            super::resolve("//server/share/my dir/bar.ts", Some(&asset_base), true),
            "file://server/share/my%20dir/bar.ts"
        );
        assert_eq!(
            super::resolve(r"\\server\share\my dir\bar.ts", Some(&asset_base), true),
            "file://server/share/my%20dir/bar.ts"
        );
        assert_eq!(
            super::resolve(
                "//?/UNC/server/share/my dir/bar.ts",
                Some(&asset_base),
                true
            ),
            "file://server/share/my%20dir/bar.ts"
        );
        assert_eq!(
            super::resolve(
                r"\\?\UNC\server\share\my dir\bar.ts",
                Some(&asset_base),
                true
            ),
            "file://server/share/my%20dir/bar.ts"
        );
    }

    #[test]
    fn meta_url_non_native_stays_on_page_base() {
        let web_base = url::Url::parse("https://example.com/app/").unwrap();
        assert_eq!(
            super::resolve("/foo/bar.ts", Some(&web_base), false),
            "https://example.com/foo/bar.ts"
        );
    }
}
