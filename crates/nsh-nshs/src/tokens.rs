//! The app's design tokens as `nsh`'s `Tokens` interface (what nsh's
//! bundler writes to `.nsh/types/nsh/tokens.d.ts` from `nsh.json`'s
//! `"theme"`): `token("primary")` is checked against their names.

use std::fmt::Write as _;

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
