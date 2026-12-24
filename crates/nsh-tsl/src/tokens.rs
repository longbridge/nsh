//! The app's design tokens as `nsh`'s `Tokens` interface (what nsh's
//! bundler writes to `.nsh/types/nsh/tokens.d.ts` from `nsh.json`'s
//! `"theme"`): `token("primary")` is checked against their names.

use std::{fmt::Write as _, path::Path};

/// The tokens of the app whose entry module is `path`: the `"theme"` of
/// the nearest `nsh.json` above it over the default's (`nsh_base::Theme`),
/// or the default's.
pub(crate) fn app_tokens(path: &str) -> nsh_core::element::Tokens {
    let theme = Path::new(path).ancestors().skip(1).find_map(|dir| {
        let text = std::fs::read_to_string(dir.join("nsh.json")).ok()?;
        let config: serde_json::Value = serde_json::from_str(&text).ok()?;
        Some(match config.get("theme")? {
            serde_json::Value::String(file) => std::fs::read_to_string(dir.join(file)).ok()?,
            v => v.to_string(),
        })
    });
    theme
        .and_then(|json| nsh_base::Theme::from_json_lenient(&json).ok())
        .map(|(theme, _)| theme.into_tokens())
        .unwrap_or_else(|| nsh_base::Theme::default().into_tokens())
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
