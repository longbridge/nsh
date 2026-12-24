//! The app's design tokens as `nsh`'s `Tokens` interface (what nsh's
//! bundler writes to `.nsh/types/nsh/tokens.d.ts` from `nsh.json`'s
//! `"theme"`): `token("primary")` is checked against their names.

use std::{fmt::Write as _, path::Path};

/// The tokens of the app whose entry module is `path`: the `"theme"` of
/// the nearest `nsh.json` above it over the default's (`nsh_base::Theme`),
/// or the default's.
pub(crate) fn app_tokens(path: &str) -> nsh_core::element::Tokens {
    app_theme(path)
        .and_then(|json| nsh_base::Theme::from_json_lenient(&json).ok())
        .map(|(theme, _)| theme.into_tokens())
        .unwrap_or_else(|| nsh_base::Theme::default().into_tokens())
}

/// The nearest `nsh.json` above the entry module `path`: its directory
/// and contents.
fn app_config(path: &str) -> Option<(std::path::PathBuf, serde_json::Value)> {
    Path::new(path).ancestors().skip(1).find_map(|dir| {
        let text = std::fs::read_to_string(dir.join("nsh.json")).ok()?;
        Some((dir.to_path_buf(), serde_json::from_str(&text).ok()?))
    })
}

/// The `"theme"` of the app's `nsh.json` (JSON; a file it names read), if
/// any.
pub(crate) fn app_theme(path: &str) -> Option<String> {
    let (dir, config) = app_config(path)?;
    Some(match config.get("theme")? {
        serde_json::Value::String(file) => std::fs::read_to_string(dir.join(file)).ok()?,
        v => v.to_string(),
    })
}

/// What `appInfo()` reports, as JSON: the app's `nsh.json`'s `"id"`,
/// `"name"`, `"version"` and `"build"` (`null` where it has none), as
/// a development build (nsh's bundler's `app_json`).
pub(crate) fn app_info_json(path: &str) -> String {
    let config = app_config(path).map(|(_, c)| c).unwrap_or_default();
    let text = |key: &str| config.get(key).and_then(|v| v.as_str()).map(str::to_owned);
    serde_json::json!({
        "id": text("id"),
        "name": text("name"),
        "version": text("version"),
        "build": config.get("build").and_then(|v| v.as_u64()),
        "development": true,
    })
    .to_string()
}

/// The appearance the app's `nsh.json` asks for (`"appearance"`).
pub(crate) fn app_appearance(path: &str) -> nsh_core::platform::Appearance {
    use nsh_core::platform::Appearance;
    let config = app_config(path).map(|(_, c)| c);
    match config
        .as_ref()
        .and_then(|c| c.get("appearance"))
        .and_then(|v| v.as_str())
    {
        Some("light") => Appearance::Light,
        Some("dark") => Appearance::Dark,
        _ => Appearance::System,
    }
}

/// `decl` (`nsh`'s declarations) with the members of `tokens` in its empty
/// `Tokens` interface.
pub(crate) fn with_tokens(decl: &str, tokens: &nsh_core::element::Tokens) -> String {
    let mut names: Vec<(&str, &str)> = tokens
        .colors()
        .map(|(n, _)| (n, "string"))
        .chain(tokens.numbers().map(|(n, _)| (n, "number")))
        .chain(tokens.fonts().map(|(n, _)| (n, "string")))
        .collect();
    names.sort_unstable();
    names.dedup_by_key(|(n, _)| *n);
    let mut members = String::from("export interface Tokens {\n");
    for (name, ty) in names {
        let _ = writeln!(members, "  {name:?}: {ty};");
    }
    members.push('}');
    decl.replacen("export interface Tokens {}", &members, 1)
}
