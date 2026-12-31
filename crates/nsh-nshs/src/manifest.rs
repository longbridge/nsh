//! What an app brings besides its code: what its `nsh.json` says that its
//! VM reads, and its translations. Read from the app's directory once, and
//! kept with the compiled app ([`crate::Package`]).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::resolve;

/// What tells a cached app's compilation apart beside its sources (the JSX
/// transform has no settings that change).
const CACHE_OPTIONS: &str = "nsh";

/// An app's settings and data, as its files give them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Manifest {
    /// The app's directory ([`app_dir`]), which its assets are named from.
    #[serde(default)]
    pub(crate) dir: PathBuf,
    /// The modules in this directory count what of them runs
    /// ([`crate::Options::coverage`]).
    #[serde(skip)]
    pub(crate) coverage: Option<PathBuf>,
    /// The theme file (`"theme"`), JSON.
    pub(crate) theme: Option<String>,
    /// The Tailwind configuration (`"tailwind"`), JSON.
    pub(crate) tailwind: Option<String>,
    /// What `appInfo()` reports, as JSON: `"id"`, `"name"`, `"version"` and
    /// `"build"` (`null` where it has none).
    pub(crate) app_info: String,
    /// The appearance asked for (`"appearance"`).
    pub(crate) appearance: Option<String>,
    /// What the status bar shows by default (`"statusBar"`), JSON.
    pub(crate) status_bar: Option<String>,
    /// The translations (`locales/`), the data of its languages
    /// (`"locales"`) and time zones (`"timeZones"`), as
    /// `nsh_i18n::bundle_json` writes them.
    pub(crate) i18n: Option<String>,
    /// The app takes extension packages (`"extensions"`).
    #[serde(default)]
    pub(crate) extensions: bool,
    /// What its imports name (`"resolve"`).
    #[serde(default)]
    pub(crate) resolve: resolve::Settings,
}

impl Manifest {
    /// What tells the app's compilation apart beside its sources.
    pub(crate) fn cache_options(&self) -> String {
        let imports = serde_json::to_string(&self.resolve).unwrap_or_default();
        match &self.coverage {
            Some(root) => format!("{CACHE_OPTIONS} {imports} covered {}", root.display()),
            None => format!("{CACHE_OPTIONS} {imports}"),
        }
    }

    /// [`Manifest::read`], counting what runs of the modules in `coverage`.
    pub(crate) fn covered(path: &str, coverage: Option<&Path>) -> Self {
        Self {
            coverage: coverage.map(Path::to_path_buf),
            ..Self::read(path)
        }
    }

    /// Of the app whose entry module is `path`: the `nsh.json` in its
    /// directory ([`app_dir`]), and what lies beside that.
    pub(crate) fn read(path: &str) -> Self {
        let dir = app_dir(Path::new(path));
        let config = config(&dir).unwrap_or_default();
        let text = |key: &str| config.get(key).and_then(|v| v.as_str()).map(str::to_owned);
        Self {
            theme: config.get("theme").and_then(|theme| match theme {
                serde_json::Value::String(file) => std::fs::read_to_string(dir.join(file)).ok(),
                theme => Some(theme.to_string()),
            }),
            tailwind: config.get("tailwind").map(ToString::to_string),
            // (As a development build: nsh's bundler's `app_json`.)
            app_info: serde_json::json!({
                "id": text("id"),
                "name": text("name"),
                "version": text("version"),
                "build": config.get("build").and_then(|v| v.as_u64()),
                "development": true,
            })
            .to_string(),
            appearance: text("appearance"),
            status_bar: config.get("statusBar").map(ToString::to_string),
            i18n: i18n(&dir, &config),
            extensions: config.get("extensions").is_some(),
            resolve: resolve::Settings::read(&dir, &config),
            dir,
            coverage: None,
        }
    }

    /// The app's design tokens: its theme's over the default's
    /// (`nsh_base::Theme`), or the default's.
    pub(crate) fn tokens(&self) -> nsh_core::element::Tokens {
        self.theme
            .as_ref()
            .and_then(|json| nsh_base::Theme::from_json_lenient(json).ok())
            .map(|(theme, _)| theme.into_tokens())
            .unwrap_or_else(|| nsh_base::Theme::default().into_tokens())
    }

    /// The appearance the app asks for.
    pub(crate) fn appearance(&self) -> nsh_core::platform::Appearance {
        use nsh_core::platform::Appearance;
        match self.appearance.as_deref() {
            Some("light") => Appearance::Light,
            Some("dark") => Appearance::Dark,
            _ => Appearance::System,
        }
    }

    /// What the status bar shows by default.
    pub(crate) fn status_bar(&self) -> Option<nsh_core::StatusBarSetting> {
        let json = serde_json::from_str(self.status_bar.as_ref()?).ok()?;
        Some(nsh_core::StatusBarSetting::from_json(&json))
            .filter(|setting| *setting != nsh_core::StatusBarSetting::default())
    }
}

/// The `nsh.json` in `dir`.
pub(crate) fn config(dir: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(dir.join("nsh.json")).ok()?;
    serde_json::from_str(&text).ok()
}

/// The directory of the app with entry module `entry`, where its `nsh.json`
/// is, as nsh's bundler finds it (`nsh_bundler::app_dir`): the entry's own,
/// or the nearest one up whose `"entry"` is there or above it; else the
/// entry's with an `App.tsx`; else the nearest one up with either.
pub fn app_dir(entry: &Path) -> PathBuf {
    let dir = entry.parent().unwrap_or(Path::new(""));
    let has_config = |d: &&Path| d.join("nsh.json").is_file();
    let has_entry = |d: &&Path| d.join("App.tsx").is_file();
    if has_config(&dir) {
        return dir.to_owned();
    }
    let above = dir.ancestors().skip(1);
    let root = above.clone().find(has_config);
    let names_entry = root.filter(|root| {
        let config = config(root).unwrap_or_default();
        (config["entry"].as_str())
            .and_then(|named| Some(root.join(named).parent()?.to_owned()))
            // (`"./app/App.tsx"`.)
            .is_some_and(|named| dir.starts_with(named.components().collect::<PathBuf>()))
    });
    (names_entry)
        .or_else(|| Some(dir).filter(has_entry))
        .or(root)
        .or_else(|| above.clone().find(has_entry))
        .unwrap_or(dir)
        .to_owned()
}

/// The app's translations and language data, as the bundler gives them
/// (`nsh_bundler::i18n_json`).
fn i18n(dir: &Path, config: &serde_json::Value) -> Option<String> {
    let translations = nsh_i18n::read_translations(dir)
        .map_err(|e| log::warn!("{e}"))
        .unwrap_or_default();
    let list = |key: &str| {
        config.get(key).and_then(|v| v.as_array()).map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect::<Vec<_>>()
        })
    };
    nsh_i18n::bundle_json(
        &translations,
        list("locales").as_deref(),
        &list("timeZones").unwrap_or_default(),
        |warning| log::warn!("nsh.json: {warning}"),
    )
}
