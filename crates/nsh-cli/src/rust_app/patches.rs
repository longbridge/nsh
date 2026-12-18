//! The `[patch]` tables of the generated workspace root: nsh's own (its
//! crates from a checkout, the app's nshm) and the app's, which Cargo only
//! reads from the root (#6636).

use std::path::Path;

/// The table being read: its source and, for `[patch.<source>.<name>]`,
/// the crate and its keys so far.
type Table = Option<(String, Option<(String, Vec<String>)>)>;

/// The `[patch.<source>]` tables of a manifest, in order: each source
/// (`crates-io` or a registry or Git URL, unquoted) with its entries, a
/// crate name and its inline value.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Patches(Vec<(String, Vec<(String, String)>)>);

impl Patches {
    /// Patches `name` from `source` with `value`, unless it is patched
    /// there already: the patch kept is returned then.
    pub(super) fn add(&mut self, source: &str, name: &str, value: String) -> Option<&str> {
        let index = match self.0.iter().position(|(s, _)| s == source) {
            Some(i) => i,
            None => {
                self.0.push((source.to_owned(), Vec::new()));
                self.0.len() - 1
            }
        };
        let entries = &mut self.0[index].1;
        if let Some(i) = entries.iter().position(|(n, _)| n == name) {
            return Some(entries[i].1.as_str());
        }
        entries.push((name.to_owned(), value));
        None
    }

    /// The tables as TOML.
    pub(super) fn to_toml(&self) -> String {
        let mut out = String::new();
        for (source, entries) in &self.0 {
            if entries.is_empty() {
                continue;
            }
            out.push_str(&format!("\n[patch.{}]\n", table_key(source)));
            for (name, value) in entries {
                out.push_str(&format!("{} = {value}\n", table_key(name)));
            }
        }
        out
    }

    /// The `[patch.*]` tables of the manifest `text` in `dir`, relative
    /// `path`s made absolute. Both forms are read: entries of
    /// `[patch.<source>]` and `[patch.<source>.<name>]` tables.
    pub(super) fn of_manifest(text: &str, dir: &Path) -> Self {
        let mut patches = Self::default();
        // The table being read: its source and, for `[patch.<s>.<name>]`,
        // the crate and its keys so far.
        let mut table: Table = None;
        let mut pending: Option<(String, String)> = None;
        let flush = |patches: &mut Self, table: &mut Table| {
            if let Some((source, Some((name, keys)))) = table.take() {
                let value = format!("{{ {} }}", keys.join(", "));
                patches.add(&source, &name, absolute_paths(&value, dir));
            }
        };
        for line in text.lines() {
            let t = line.trim();
            if let Some((_, value)) = &mut pending {
                value.push(' ');
                value.push_str(strip_comment(t));
                if balanced(value) {
                    let (name, value) = pending.take().unwrap();
                    if let Some((source, None)) = &table {
                        patches.add(source, &name, absolute_paths(&value, dir));
                    }
                }
                continue;
            }
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            if t.starts_with('[') {
                flush(&mut patches, &mut table);
                table = t
                    .strip_prefix('[')
                    .and_then(|h| h.split('#').next())
                    .and_then(|h| h.trim_end().strip_suffix(']'))
                    .filter(|h| !h.starts_with('['))
                    .and_then(|h| h.trim().strip_prefix("patch."))
                    .and_then(|rest| {
                        let (source, rest) = first_key(rest)?;
                        match rest.strip_prefix('.') {
                            None if rest.is_empty() => Some((source, None)),
                            Some(name) => {
                                let (name, rest) = first_key(name)?;
                                rest.is_empty()
                                    .then_some((source, Some((name, Vec::new()))))
                            }
                            None => None,
                        }
                    });
                continue;
            }
            let Some((source, sub)) = &mut table else {
                continue;
            };
            let Some((key, value)) = t.split_once('=') else {
                continue;
            };
            let key = unquote(key.trim());
            let value = strip_comment(value.trim()).to_owned();
            match sub {
                Some((_, keys)) => keys.push(format!("{} = {value}", table_key(&key))),
                None if balanced(&value) => {
                    let source = source.clone();
                    patches.add(&source, &key, absolute_paths(&value, dir));
                }
                None => pending = Some((key, value)),
            }
        }
        flush(&mut patches, &mut table);
        patches
    }

    /// Its entries: source, crate and value.
    pub(super) fn entries(&self) -> impl Iterator<Item = (&str, &str, &str)> {
        self.0.iter().flat_map(|(source, entries)| {
            entries
                .iter()
                .map(move |(name, value)| (source.as_str(), name.as_str(), value.as_str()))
        })
    }
}

/// A TOML key: bare when it can be.
fn table_key(key: &str) -> String {
    if !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        key.to_owned()
    } else {
        format!("{key:?}")
    }
}

/// The first key of a dotted TOML key, unquoted, and the rest.
fn first_key(s: &str) -> Option<(String, &str)> {
    let s = s.trim_start();
    if let Some(q) = s.chars().next().filter(|c| *c == '"' || *c == '\'') {
        let end = s[1..].find(q)? + 1;
        return Some((s[1..end].to_owned(), s[end + 1..].trim_start()));
    }
    let end = s.find('.').unwrap_or(s.len());
    Some((s[..end].trim().to_owned(), &s[end..]))
}

fn unquote(s: &str) -> String {
    first_key(s).map_or_else(|| s.to_owned(), |(k, _)| k)
}

/// Whether `value` closes every `{` and `[` it opens, quotes aside.
fn balanced(value: &str) -> bool {
    let mut depth = 0i32;
    let mut quote = None;
    for c in value.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '{' | '[') => depth += 1,
            (None, '}' | ']') => depth -= 1,
            _ => {}
        }
    }
    depth <= 0
}

/// `value` up to a `#` outside quotes.
fn strip_comment(value: &str) -> &str {
    let mut quote = None;
    for (i, c) in value.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '#') => return value[..i].trim_end(),
            _ => {}
        }
    }
    value
}

/// The inline value with its `path = "…"` made absolute (relative to `dir`,
/// the manifest's): the generated workspace is elsewhere.
fn absolute_paths(value: &str, dir: &Path) -> String {
    let mut out = String::new();
    let mut rest = value;
    while let Some(i) = rest.find("path") {
        let before = rest[..i].trim_end();
        let boundary = before.is_empty() || before.ends_with('{') || before.ends_with(',');
        let after = rest[i + 4..].trim_start();
        let quoted = after.strip_prefix('=').map(str::trim_start).and_then(|v| {
            let q = v.chars().next().filter(|c| *c == '"' || *c == '\'')?;
            let end = v[1..].find(q)? + 1;
            Some((&v[1..end], &v[end + 1..]))
        });
        match (boundary, quoted) {
            (true, Some((path, tail))) => {
                let full = dir.join(path);
                out.push_str(&rest[..i]);
                // Forward slashes: Cargo accepts them everywhere, and a
                // Windows `dir` joined with `a/b` would otherwise mix both.
                let full = full.to_string_lossy().replace('\\', "/");
                out.push_str(&format!("path = {full:?}"));
                rest = tail;
            }
            _ => {
                out.push_str(&rest[..i + 4]);
                rest = &rest[i + 4..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_table_forms_and_rewrites_paths() {
        let text = r#"
[package]
name = "app"

[dependencies]
wgpu = "=29.0.3"

[patch.crates-io]
wgpu-hal = { path = "../forks/wgpu-hal" } # fork
"naga" = { git = "https://example.com/naga", rev = "abc" }
multi = {
  path = "vendor/multi", # vendored
}

[patch."https://github.com/o/r"]
dep = { path = "/abs/dep" }

[patch.crates-io.zeta]
path = "z"

[profile.dev]
opt-level = 1
"#;
        let p = Patches::of_manifest(text, Path::new("/app"));
        let entries: Vec<_> = p.entries().collect();
        assert_eq!(
            entries,
            vec![
                (
                    "crates-io",
                    "wgpu-hal",
                    r#"{ path = "/app/../forks/wgpu-hal" }"#
                ),
                (
                    "crates-io",
                    "naga",
                    r#"{ git = "https://example.com/naga", rev = "abc" }"#
                ),
                ("crates-io", "multi", r#"{ path = "/app/vendor/multi", }"#),
                ("crates-io", "zeta", r#"{ path = "/app/z" }"#),
                ("https://github.com/o/r", "dep", r#"{ path = "/abs/dep" }"#),
            ]
        );
        let toml = p.to_toml();
        assert!(toml.contains("\n[patch.crates-io]\nwgpu-hal = "));
        assert!(toml.contains("\n[patch.\"https://github.com/o/r\"]\ndep = "));
    }

    #[test]
    fn first_patch_wins() {
        let mut p = Patches::default();
        assert_eq!(p.add("crates-io", "a", "{ path = \"/nsh\" }".into()), None);
        assert_eq!(
            p.add("crates-io", "a", "{ path = \"/app\" }".into()),
            Some("{ path = \"/nsh\" }")
        );
        assert_eq!(
            p.to_toml(),
            "\n[patch.crates-io]\na = { path = \"/nsh\" }\n"
        );
    }

    #[test]
    fn no_patch_tables() {
        assert_eq!(
            Patches::of_manifest("[package]\nname = \"x\"\npath = \"y\"\n", Path::new("/")),
            Patches::default()
        );
    }
}
