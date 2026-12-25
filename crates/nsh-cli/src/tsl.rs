//! `--vm tsl` where the app's JavaScript runs in another engine, the
//! browser's (`--target web`): ts-lite checks the app's TypeScript and makes
//! what only its language has TypeScript, before the bundler takes it.

use std::sync::OnceLock;

use nsh_bundler::Checker;

static CHECKER: OnceLock<Checker> = OnceLock::new();

/// What the builds of this command check the app with ([`check_builds`]).
pub(crate) fn checker() -> Option<Checker> {
    CHECKER.get().cloned()
}

/// Has the builds of this command check the app with ts-lite.
#[cfg(feature = "tsl")]
pub(crate) fn check_builds() -> anyhow::Result<()> {
    use nsh_bundler::{Checked, CheckedSource};

    let canonical = |path: std::path::PathBuf| dunce::canonicalize(&path).unwrap_or(path);
    let _ = CHECKER.set(Checker::new(move |entry| {
        let checked = nsh_tsl::check::check(entry, &crate::ui_sets()).map_err(|e| e.to_string())?;
        Ok(Checked {
            files: checked.files.into_iter().map(canonical).collect(),
            sources: checked
                .sources
                .into_iter()
                .map(|s| {
                    let source = CheckedSource {
                        code: s.code,
                        map: s.map,
                    };
                    (canonical(s.path), source)
                })
                .collect(),
            modules: [(
                nsh_tsl::check::RUNTIME_SPECIFIER.to_owned(),
                nsh_tsl::check::RUNTIME.to_owned(),
            )]
            .into(),
        })
    }));
    Ok(())
}

/// Has the builds of this command check the app with ts-lite.
#[cfg(not(feature = "tsl"))]
pub(crate) fn check_builds() -> anyhow::Result<()> {
    anyhow::bail!(
        "this nsh is built without ts-lite: build it from a checkout with \
         `cargo build -p nsh-cli --features tsl`"
    )
}
